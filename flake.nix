{
  # Dev shell for the browser build (handoff/wasm-server.md): rust with the
  # wasm32-unknown-emscripten std, emscripten, node and pnpm.
  #   nix develop --command pnpm build:web
  # The desktop app does not need it (Tauri's system libraries come from the
  # host, not from here).
  description = "sps: browser build dev shell";

  # tarball / git URLs, not `github:`: that scheme resolves branches through
  # api.github.com, whose anonymous rate limit the office IP keeps hitting
  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixos-unstable/nixexprs.tar.xz";
    rust-overlay = {
      url = "git+https://github.com/oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-darwin" ];
      shell = system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ (import rust-overlay) ];
          };
          # nixpkgs' rustc has no std for emscripten; rust-overlay ships it
          rust = pkgs.rust-bin.stable.latest.default.override {
            targets = [ "wasm32-unknown-emscripten" ];
          };
        in
        pkgs.mkShell {
          # emscripten's version is what CI pins (EMSDK_VERSION in ci.yml)
          packages = [ rust pkgs.emscripten pkgs.nodejs pkgs.pnpm ];

          # CC/CXX/CXXFLAGS for the target are in src-tauri/.cargo/config.toml
          shellHook = ''
            # emscripten's cache in the nix store is read-only; give it a
            # writable one (gitignored)
            export EM_CACHE="$PWD/.emcache"
            mkdir -p "$EM_CACHE"
          '';
        };
    in
    {
      devShells = nixpkgs.lib.genAttrs systems (system: {
        default = shell system;
      });
    };
}
