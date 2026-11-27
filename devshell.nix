{
  mkShell,
  rustup,
  gst_all_1,
  pipewire,
  pkg-config,
}:
let
  overrides = (builtins.fromTOML (builtins.readFile ./rust-toolchain.toml));
in
mkShell {
  RUSTC_VERSION = overrides.toolchain.channel;
  shellHook = ''
    export PATH=$PATH:''${CARGO_HOME:-~/.cargo}/bin
    export PATH=$PATH:''${RUSTUP_HOME:-~/.rustup}/toolchains/$RUSTC_VERSION-x86_64-unknown-linux-gnu/bin/
  '';
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [
    rustup
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-libav
    pipewire
  ];
}
