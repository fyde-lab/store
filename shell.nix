# Same pins as ../server/shell.nix: bump both together.
{ pkgs ? import (builtins.fetchTarball {
    # nixos-26.11, 2026-12-06
    url = "https://github.com/NixOS/nixpkgs/archive/dd3cfcafd3168dacca0c76edcb40f60247041ade.tar.gz";
    sha256 = "10nsp2fbam3imvd36mb2h47ma0ysj963z0ipgvyv0k18pl3r9hjg";
  }) {
    overlays = [
      (import (builtins.fetchTarball {
        # oxalica/rust-overlay master, 2026-12-06
        url = "https://github.com/oxalica/rust-overlay/archive/3c1261f35bbe790053bfd44c4878ff968f70842e.tar.gz";
        sha256 = "0dz202cssacnafc9jfsf72awwr355qk25ypac7c753bgkgyr5li0";
      }))
    ];
  }
}:

let
  # The version comes from rust-toolchain.toml (shared with CI and the
  # Dockerfile); the shell adds the editor components on top.
  rustToolchain = (pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml).override {
    extensions = [ "rust-src" "clippy" "rustfmt" "rust-analyzer" ];
  };
in
pkgs.mkShell {
  packages = [
    rustToolchain
    pkgs.cargo-deny
  ];
}
