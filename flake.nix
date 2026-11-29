{
  description = "ytmusic-tui — a lightweight, beautiful YouTube Music terminal client";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs { inherit system; };
        runtimeDeps = [ pkgs.yt-dlp ];
        nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
        buildInputs = [ pkgs.alsa-lib pkgs.openssl ];
      in
      {
        packages.default = pkgs.rustPlatform.buildRustPackage {
          pname = "ytmusic-tui";
          version = "0.1.0";
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          inherit nativeBuildInputs buildInputs;
          # nixpkgs' cargo hook forces libsqlite3-sys to link a system sqlite; the bundled build is what we ship.
          preBuild = "export LIBSQLITE3_SYS_USE_PKG_CONFIG=0";
          postInstall = ''
            wrapProgram $out/bin/ytmusic-tui --prefix PATH : ${pkgs.lib.makeBinPath runtimeDeps}
          '';
          meta.mainProgram = "ytmusic-tui";
        };

        apps.default = flake-utils.lib.mkApp { drv = self.packages.${system}.default; };

        devShells.default = pkgs.mkShell {
          inherit buildInputs;
          nativeBuildInputs = nativeBuildInputs ++ runtimeDeps ++ [
            pkgs.cargo
            pkgs.rustc
            pkgs.clippy
            pkgs.rustfmt
            pkgs.rust-analyzer
            pkgs.cargo-deny
            pkgs.cargo-machete
          ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          shellHook = "git config core.hooksPath .githooks";
        };
      }
    );
}
