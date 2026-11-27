# `wavelength`

A simple gstreamer tcp server that accepts AAC audio and forwards it to a sink (Pipewire by default). Optionally
starts a Websocket server for simple status messages, inspired by Soloist (but much simpler).

## Usage

## Websocket Messages

Messages are JSON encoded. The `type` field specifies the type of the message.

### `status`

Example: `{"type":"status","playing":true,"client":"10.0.0.3:1234"}`

Current playback status. `client` is set to `null` if `playing` is `false`. This message is emitted whenever the
playback status changes or on connection to the Websocket server.
