#![cfg_attr(not(feature = "websocket"), allow(unused))]

use clap::Parser;
use eyre::{ContextCompat, Result, WrapErr, eyre};
use gst::prelude::*;
use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};
use std::future::pending;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::ExitCode;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::{select, task};
use tracing::{Instrument, error, info, info_span, warn};

static DEFAULT_SINK: &str = "audio/x-raw,layout=interleaved ! pipewiresink sync=false";
const DEFAULT_PORT: u16 = 5000;

#[cfg(feature = "websocket")]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type")]
enum WsMessage {
    Status(Status),
}

#[derive(Clone, Debug, Default, Serialize)]
struct Status {
    playing: bool,
    client: Option<SocketAddr>,
}

#[derive(clap::Parser, Debug)]
#[command(version, about)]
/// Receive an AAC audio and play it back (by default via pipewire).
/// Optionally provides a WebSocket server to detect if a stream is currently being received or not.
struct Cli {
    /// Gstreamer pipeline syntax that the audio stream gets processed with
    #[arg(short, long, default_value_t=DEFAULT_SINK.to_string())]
    sink: String,
    /// Port that the tcp server listens on
    #[arg(short, long, default_value_t=DEFAULT_PORT)]
    tcp_port: u16,
    #[cfg(feature = "websocket")]
    /// Port to start the WebSocket event server on. If not given, no server is started.
    #[arg(short, long)]
    websocket_port: Option<u16>,
}

/// Handle an audio stream from a client
///
/// Blocks until the client has disconnected (socket is closed) or an error with playback occurs
/// (this drops the socket, disconnecting the client as well).
async fn handle_audio_connection(args: &Cli, mut stream: TcpStream) -> Result<()> {
    info!("client connected");

    let pipeline = gst::parse::launch(&format!(
        "appsrc name=src ! aacparse ! decodebin ! audioconvert ! audioresample ! {}",
        args.sink
    ))
    .wrap_err("gst launch failed")?
    .downcast::<gst::Pipeline>()
    .map_err(|_| eyre!("top-level gst element was not a pipeline"))?;

    let appsrc = pipeline
        .by_name("src")
        .wrap_err("gst appsrc was missing")?
        .downcast::<gst_app::AppSrc>()
        .map_err(|_| eyre!("gst appsrc type error"))?;

    pipeline.set_state(gst::State::Playing)?;

    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break, // client disconnected
            Ok(n) => {
                let buffer = gst::Buffer::from_slice(buf[..n].to_vec());
                if appsrc.push_buffer(buffer).is_err() {
                    break; // pipeline failed or is shutting down
                }
            }
        }
    }

    let _ = appsrc.end_of_stream();

    let mut result = Ok(());

    let bus = pipeline.bus().wrap_err("pipeline is missing bus")?;
    if let Some(msg) = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(2),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    ) && let gst::MessageView::Error(err) = msg.view()
    {
        result = Err(eyre!(
            "pipeline error on eos: {} ({:?})",
            err.error(),
            err.debug()
        ));
    }

    pipeline
        .set_state(gst::State::Null)
        .wrap_err("disabling pipeline failed")?;
    result
}

fn make_ipv6_listener(port: u16) -> Result<TcpListener> {
    // we use socket2 to create a ipv6 only socket. By default most Linux configurations use dual stack
    // automatically when setting up an ipv6 socket, but I don't want to rely on that.
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(true)?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port).into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;

    let std_listener: std::net::TcpListener = socket.into();
    TcpListener::from_std(std_listener).map_err(Into::into)
}

async fn accept_audio_tcp_conn(
    status_tx: &watch::Sender<Status>,
    cli: &Cli,
    listener_v4: &TcpListener,
    listener_v6: Option<&TcpListener>,
) -> Result<()> {
    let (stream, _) = match listener_v6 {
        Some(listener_v6) => select!(
            result = listener_v4.accept() => result.wrap_err("failed to accept IPv4 connection")?,
            result = listener_v6.accept() => result.wrap_err("failed to accept IPv6 connection")?,
        ),
        None => listener_v4
            .accept()
            .await
            .wrap_err("failed to accept IPv4 connection")?,
    };
    let client = stream.peer_addr().wrap_err("failed to get peer address")?;
    status_tx
        .send(Status {
            playing: true,
            client: Some(client),
        })
        .ok();
    // do NOT spawn a task, we do not want to accept multiple client sending audio at the same time.
    handle_audio_connection(cli, stream)
        .instrument(info_span!("process_client_audio", ?client))
        .await
        .inspect_err(|error| error!(?client, ?error, "client disconnected with error: {}", error))
}

#[tracing::instrument(skip_all, fields(port = %cli.tcp_port))]
async fn handle_audio_tcp(status_tx: watch::Sender<Status>, cli: Cli) -> Result<!> {
    let listener_v4 = TcpListener::bind((IpAddr::V4(Ipv4Addr::UNSPECIFIED), cli.tcp_port))
        .await
        .wrap_err("failed to bind ipv4 tcp listener")?;

    let listener_v6 = make_ipv6_listener(cli.tcp_port)
        .inspect_err(|error| warn!(?error, "failed to bind ipv6 tcp listener: {error}"))
        .ok();

    info!("audio listener started on port {}", cli.tcp_port);

    loop {
        if let Err(error) =
            accept_audio_tcp_conn(&status_tx, &cli, &listener_v4, listener_v6.as_ref()).await
        {
            error!(?error, "audio communication failed: {error}");
        }
        status_tx.send(Status::default()).ok();
    }
}

#[cfg(feature = "websocket")]
async fn handle_websocket_connection(
    mut status_rx: watch::Receiver<Status>,
    stream: TcpStream,
) -> Result<()> {
    let mut websocket = async_tungstenite::tokio::accept_async(stream).await?;
    status_rx.mark_changed();
    loop {
        status_rx.changed().await?;
        let status = status_rx.borrow().clone();
        if let Err(err) = websocket
            .send(async_tungstenite::tungstenite::protocol::Message::text(
                serde_json::to_string(&WsMessage::Status(status))?,
            ))
            .await
        {
            return match err {
                async_tungstenite::tungstenite::Error::ConnectionClosed
                | async_tungstenite::tungstenite::Error::AlreadyClosed => {
                    info!("connection closed");
                    Ok(())
                }
                _ => Err(eyre::Report::from(err)),
            };
        }
    }
}

#[cfg(feature = "websocket")]
async fn accept_websocket_conn_in_bg(
    status_rx: watch::Receiver<Status>,
    listener_v4: &TcpListener,
    listener_v6: Option<&TcpListener>,
) -> Result<task::JoinHandle<()>> {
    let (stream, _) = match listener_v6 {
        Some(listener_v6) => select!(
            result = listener_v4.accept() => result.wrap_err("failed to accept IPv4 connection")?,
            result = listener_v6.accept() => result.wrap_err("failed to accept IPv6 connection")?,
        ),
        None => listener_v4
            .accept()
            .await
            .wrap_err("failed to accept IPv4 connection")?,
    };
    let client = stream.peer_addr().wrap_err("failed to get peer address")?;
    // spawn in a task to handle multiple parallel connections
    Ok(tokio::spawn(async move {
        if let Err(error) = handle_websocket_connection(status_rx, stream)
            .instrument(info_span!("process_client_ws", ?client))
            .await
        {
            error!(?client, ?error, "websocket communication failed: {error}");
        }
    }))
}

#[cfg(feature = "websocket")]
#[tracing::instrument(skip(status_rx))]
async fn handle_webocket_tcp(status_rx: watch::Receiver<Status>, port: u16) -> Result<!> {
    let listener_v4 = TcpListener::bind((IpAddr::V4(Ipv4Addr::UNSPECIFIED), port))
        .await
        .wrap_err("failed to bind ipv4 tcp listener")?;

    let listener_v6 = make_ipv6_listener(port)
        .inspect_err(|error| warn!(?error, "failed to bind ipv6 tcp listener: {error}"))
        .ok();

    info!("websocket server started on port {}", port);

    loop {
        if let Err(error) =
            accept_websocket_conn_in_bg(status_rx.clone(), &listener_v4, listener_v6.as_ref()).await
        {
            error!(?error, "websocket connection failed: {error}");
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    tracing_subscriber::fmt::try_init()
        .map_err(|e| eyre!(e))
        .expect("failed initializing logging");

    gst::init().expect("failed initializing gstreamer");

    let (status_tx, status_rx) = watch::channel(Status::default());

    let ctrl_c = tokio::signal::ctrl_c();
    let ws_task = async move {
        #[cfg(feature = "websocket")]
        if let Some(ws_port) = cli.websocket_port {
            return tokio::spawn(handle_webocket_tcp(status_rx, ws_port)).await;
        }
        pending::<std::result::Result<Result<!>, task::JoinError>>().await
    };
    let audio_task = tokio::spawn(handle_audio_tcp(status_tx, cli));

    select!(
        _ = ctrl_c => {
            info!("shutting down...");
            ExitCode::SUCCESS
        },
        result = audio_task => {
            match result {
                Ok(Err(error)) => error!(?error, "server exited with error: {error}"),
                Err(join_error) => error!(?join_error, "server panicked: {join_error}"),
            }
            ExitCode::FAILURE
        }
        result = ws_task => {
            match result {
                Ok(Err(error)) => error!(?error, "websocket server exited with error: {error}"),
                Err(join_error) => error!(?join_error, "websocket server panicked: {join_error}"),
            }
            ExitCode::FAILURE
        }
    )
}
