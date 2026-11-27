{
  description = "wavelength - gstreamer-based network audio player";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    flake-utils.inputs.systems.follows = "systems";
    systems.url = "github:nix-systems/default";
  };

  outputs =
    {
      self,
      nixpkgs,
      systems,
      flake-utils,
    }:
    flake-utils.lib.eachSystem (import systems) (
      system:
      let
        pkgs = import nixpkgs { inherit system; };
      in
      {
        packages = rec {
          wavelength = pkgs.callPackage ./package.nix { };
          default = wavelength;
        };

        devShells = {
          default = pkgs.callPackage ./devshell.nix { };
        };

        checks = {
          build = pkgs.callPackage ./package.nix { };
          shell = pkgs.callPackage ./devshell.nix { };
        };
      }
    );
}
