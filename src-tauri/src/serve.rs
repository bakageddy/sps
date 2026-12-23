//! `sps serve` (feature `server`): serves the browser build, embedded in the
//! binary, over HTTP or HTTPS. It only ever hands out files: the logs are
//! read and analyzed inside each visitor's browser and never reach this
//! server. See handoff/wasm-server.md.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;
use tower_http::compression::{CompressionLayer, CompressionLevel};
use tower_http::set_header::SetResponseHeaderLayer;
use tracing::{info, warn};

/// build-web/, from `pnpm build:web` (build.rs refuses to build without it)
#[derive(rust_embed::Embed)]
#[folder = "../build-web/"]
struct Site;

pub struct Options {
    pub host: String,
    pub port: u16,
    /// PEM certificate and key; both or neither (clap enforces it)
    pub tls: Option<(PathBuf, PathBuf)>,
}

/// Run until Ctrl+C. Returns the process exit code.
pub fn main(options: Options) -> i32 {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            warn!("Cannot start the server's runtime: {e}");
            return 1;
        }
    };
    match runtime.block_on(serve(options)) {
        Ok(()) => 0,
        Err(e) => {
            warn!("{e}");
            1
        }
    }
}

async fn serve(options: Options) -> Result<(), String> {
    let addr: SocketAddr = format!("{}:{}", options.host, options.port)
        .parse()
        .map_err(|e| format!("Invalid address {}:{}: {e}", options.host, options.port))?;

    let app = Router::new()
        .fallback(asset)
        // cross-origin isolation: browsers only allow wasm threads (later)
        // on isolated pages, so serve it that way from the start
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-embedder-policy"),
            HeaderValue::from_static("require-corp"),
        ))
        // the 26 MB module shrinks a lot; Fastest keeps a first visit from
        // waiting on the compressor (repeat visits get a 304 anyway)
        .layer(CompressionLayer::new().quality(CompressionLevel::Fastest));

    // Ctrl+C: stop accepting, give open downloads a few seconds
    let handle = Handle::new();
    let shutdown = handle.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        info!("Shutting down");
        shutdown.graceful_shutdown(Some(Duration::from_secs(5)));
    });

    let service = app.into_make_service();
    match options.tls {
        Some((cert, key)) => {
            let config = RustlsConfig::from_pem_file(&cert, &key)
                .await
                .map_err(|e| {
                    format!(
                        "Cannot load the certificate {} / key {}: {e}",
                        cert.display(),
                        key.display()
                    )
                })?;
            println!("sps serving on https://{addr}");
            axum_server::bind_rustls(addr, config)
                .handle(handle)
                .serve(service)
                .await
        }
        None => {
            println!("sps serving on http://{addr}");
            axum_server::bind(addr).handle(handle).serve(service).await
        }
    }
    .map_err(|e| format!("Server on {addr} stopped: {e}"))
}

/// Every path: an embedded file, or the app's index.html for the app's own
/// routes (/threaddump etc. are client-side). A missing file with an
/// extension is a real 404, not the app.
async fn asset(uri: Uri, request_headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let (path, file) = match Site::get(path) {
        Some(file) => (path, file),
        None if !last_segment_has_extension(path) => match Site::get("index.html") {
            Some(file) => ("index.html", file),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };

    // the content hash as the ETag: an unchanged file costs a 304
    let etag = format!(
        "\"{}\"",
        file.metadata
            .sha256_hash()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let cache = if path.starts_with("_app/immutable/") {
        // SvelteKit puts a hash in these names: a new build is a new URL
        "public, max-age=31536000, immutable"
    } else {
        // index.html and /wasm/sps.* keep their names across releases
        "no-cache"
    };

    let fresh = request_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag);
    let mut response = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut response = Response::new(Body::from(file.data.into_owned()));
        if let Ok(mime) = HeaderValue::from_str(file.metadata.mimetype()) {
            response.headers_mut().insert(header::CONTENT_TYPE, mime);
        }
        response
    };
    let headers = response.headers_mut();
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, etag);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn last_segment_has_extension(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.contains('.'))
}
