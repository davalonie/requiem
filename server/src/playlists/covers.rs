//! `PUT /api/playlist-covers/{kind}/{id}`: a custom cover for one's own playlist.
//!
//! The upload (JPEG, PNG or WebP, at most 8 MiB and 24 megapixels) becomes a JPEG of at most
//! 640×640, turned upright as its EXIF says. A JPEG is decoded at a reduced scale; a PNG or WebP
//! is decoded in full, one upload at a time. Clients read it back through the usual cover verb
//! with the returned `requiem-art-…` id.
use super::*;
use crate::catalog;
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::HeaderMap,
};
use futures_util::StreamExt;
use image::{ImageDecoder, ImageFormat, ImageReader};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;
const SIDE: u32 = 640;

fn not_an_image() -> ApiError {
    refused("choose a JPEG, PNG or WebP image")
}
fn too_large(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::InvalidCommand).detail(detail)
}

/// 0.X `playlist_covers.jpeg`.
pub(crate) fn jpeg(data: &[u8]) -> Result<Vec<u8>> {
    fit(data, SIDE)
}

/// An image as a JPEG of at most `side` pixels each way, never enlarged.
pub(crate) fn fit(data: &[u8], side: u32) -> Result<Vec<u8>> {
    let reader = ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| not_an_image())?;
    let format = reader.format();
    if !matches!(
        format,
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP)
    ) {
        return Err(not_an_image());
    }
    let mut decoder = reader.into_decoder().map_err(|_| not_an_image())?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(too_large("image exceeds 24 megapixels"));
    }
    let orientation = decoder.orientation().ok();
    let reduced = match format {
        Some(ImageFormat::Jpeg) => reduced_jpeg(data, side),
        _ => None,
    };
    let mut image = match reduced {
        Some(image) => image,
        None => image::DynamicImage::from_decoder(decoder).map_err(|_| not_an_image())?,
    };
    // Like PIL's thumbnail: shrink to fit, never enlarge.
    if image.width() > side || image.height() > side {
        image = image.thumbnail(side, side);
    }
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let rgb = image.into_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&rgb)
        .map_err(|_| not_an_image())?;
    Ok(out)
}

/// A JPEG decoded straight at the smallest scale (1/2, 1/4 or 1/8) still covering the cover's
/// size, as PIL's `draft` did for 0.X: a 24-megapixel photo never exists at full size in memory.
/// `None` for the rare forms it does not handle (CMYK, 16-bit), which are decoded in full.
fn reduced_jpeg(data: &[u8], side: u32) -> Option<image::DynamicImage> {
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(data));
    let side = side as u16;
    let (width, height) = decoder.scale(side, side).ok()?;
    let format = decoder.info()?.pixel_format;
    let pixels = decoder.decode().ok()?;
    let (width, height) = (u32::from(width), u32::from(height));
    match format {
        jpeg_decoder::PixelFormat::RGB24 => {
            image::RgbImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageRgb8)
        }
        jpeg_decoder::PixelFormat::L8 => {
            image::GrayImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageLuma8)
        }
        _ => None,
    }
}

/// The bytes of an uploaded image, up to the limit.
pub(crate) async fn received(body: Body) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| invalid())?;
        if data.len() + chunk.len() > MAX_BYTES {
            return Err(too_large("image exceeds 8 MiB"));
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

/// Turns an upload into what is kept of it, one at a time.
pub(crate) async fn converted<T: Send + 'static>(
    s: &App,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let slot = s.playlists.covers.acquire().await;
    let _slot = slot.map_err(|_| ApiError::busy())?;
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| not_an_image())?
}

pub(super) async fn upload(
    State(s): State<App>,
    headers: HeaderMap,
    Path((kind, playlist_id)): Path<(String, String)>,
    body: Body,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let kind: &'static str = match kind.as_str() {
        "local" => "local",
        "mixed" => "mixed",
        _ => return Err(invalid()),
    };
    let account = p.id;
    let key = if kind == "mixed" {
        let key = catalog::normalize_uuid(&playlist_id).ok_or_else(not_found)?;
        let check = key.clone();
        s.store
            .facts
            .read(move |c| mixed::read(c, account, &check))?
            .await?
            .ok_or_else(not_found)?;
        key
    } else {
        owned(&s, &p, &grant, &playlist_id).await?;
        playlist_id.clone()
    };
    let data = received(body).await?;
    let image = converted(&s, move || jpeg(&data)).await?;
    let _writing = navidrome::Writing::start(&s, p.id, &key).await;
    if kind == "local" {
        let visible = owned(&s, &p, &grant, &key).await?;
        if visible["id"].as_str() != Some(key.as_str()) {
            return Err(not_found());
        }
    }
    let mut hash = Sha256::new();
    hash.update(format!("{kind}/{key}/{}/", p.uid).as_bytes());
    hash.update(&image);
    let token: [u8; 32] = hash.finalize().into();
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            if kind == "mixed"
                && c.query_row(
                    "SELECT 1 FROM playlists WHERE public_id=? AND account_id=?",
                    params![&uuid_bytes(&key)[..], p.id],
                    |_| Ok(()),
                )
                .optional()?
                .is_none()
            {
                return Ok(Err(not_found()));
            }
            c.execute(
                "INSERT INTO playlist_covers(kind,playlist_ref,account_id,token,image) VALUES(?,?,?,?,?)
                 ON CONFLICT(kind,playlist_ref) DO UPDATE SET
                 account_id=excluded.account_id,token=excluded.token,image=excluded.image",
                params![kind, key, p.id, &token[..], image],
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({ "coverArt": library::cover_name(&token) })))
}
