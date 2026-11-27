{
  lib,
  rustPlatform,
  pkg-config,
  gst_all_1,
  pipewire,
  nix-gitignore,
}:
let
  cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
in
rustPlatform.buildRustPackage {
  pname = "wavelength";
  version = cargoToml.package.version;

  src = nix-gitignore.gitignoreSource [ "*.nix" "flake.lock" ] ./.;
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ pkg-config ];
  buildInputs = [
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-libav
    pipewire
  ];

  cargoBuildFlags = [ ];

  doCheck = true;

  meta = {
    description = "gstreamer-based network audio player";
    mainProgram = "wavelength";
    platforms = lib.platforms.linux;
  };
}
