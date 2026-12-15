//! PNG image storage for clipboard entries.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ipc::MediaStats;
use crate::watcher::ImageData;

/// A copied file larger than this is not decoded as an image (avoids reading
/// huge files onto the watcher thread).
pub const MAX_IMAGE_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// A decoded image wider or taller than this falls back to a `File` entry.
pub const MAX_IMAGE_DIMENSION: u32 = 16384;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("media storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not encode clipboard image")]
    Png(#[from] png::EncodingError),
    #[error("could not read a stored image")]
    Decode(#[from] png::DecodingError),
}

/// Lowercase hex SHA-256 of RGBA pixels: how an image is recognised again.
pub fn image_hash(rgba: &[u8]) -> String {
    hex_sha256(rgba)
}

/// Lowercase hex SHA-256 of a copied file's raw bytes: how re-copying the
/// same image file is recognised (distinct from [`image_hash`], which hashes
/// decoded pixels).
pub fn file_hash(bytes: &[u8]) -> String {
    hex_sha256(bytes)
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Decode an image file copied in Finder/Explorer into RGBA pixels. `None`
/// when the file is too large, too big in pixels, or in a format the `image`
/// crate cannot decode (e.g. HEIC) -- the caller falls back to a `File` entry
/// for that path instead of recording an `Image` one.
pub fn decode_image_file(path: &Path) -> Option<ImageData> {
    use image::GenericImageView;

    if std::fs::metadata(path).ok()?.len() > MAX_IMAGE_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let decoded = image::load_from_memory(&bytes).ok()?;
    let (width, height) = decoded.dimensions();
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return None;
    }
    Some(ImageData {
        hash: file_hash(&bytes),
        rgba: decoded.to_rgba8().into_raw(),
        width,
        height,
    })
}

/// Decode a stored PNG back into RGBA pixels.
pub fn read_png(path: &Path) -> Result<ImageData, MediaError> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = decoder.read_info()?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "image too large"))?;
    let mut rgba = vec![0; size];
    let info = reader.next_frame(&mut rgba)?;
    rgba.truncate(info.buffer_size());
    Ok(ImageData {
        hash: image_hash(&rgba),
        rgba,
        width: info.width,
        height: info.height,
    })
}

/// Encode RGBA pixels as PNG bytes in memory, used both to save a PNG file
/// and (on macOS) to build an `NSImage` for the paste clipboard.
pub fn encode_png_bytes(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, MediaError> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // Screenshots are large; a fast encode keeps the copy from lagging.
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}

pub struct MediaStore {
    root: PathBuf,
}

impl MediaStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, MediaError> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    /// Encode RGBA pixels as a PNG and return its path and on-disk byte count.
    /// Written under a temporary name and renamed, so a failed encode never
    /// leaves a truncated `.png` behind.
    pub fn save_png(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(PathBuf, u64), MediaError> {
        let id = format!("{}-{}", std::process::id(), rand::random::<u64>());
        let path = self.root.join(format!("{id}.png"));
        let partial = self.root.join(format!("{id}.png.partial"));
        let written = Self::encode(&partial, rgba, width, height)
            .and_then(|()| Ok(std::fs::rename(&partial, &path)?));
        if let Err(err) = written {
            let _ = std::fs::remove_file(&partial);
            return Err(err);
        }
        let bytes = std::fs::metadata(&path)?.len();
        Ok((path, bytes))
    }

    fn encode(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), MediaError> {
        std::fs::write(path, encode_png_bytes(rgba, width, height)?).map_err(MediaError::from)
    }

    pub fn delete(&self, path: impl AsRef<Path>) -> Result<(), MediaError> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn stats(&self) -> Result<MediaStats, MediaError> {
        let mut stats = MediaStats {
            bytes: 0,
            images: 0,
        };
        for item in std::fs::read_dir(&self.root)? {
            let item = item?;
            if item.path().extension().is_some_and(|ext| ext == "png") {
                stats.images += 1;
                stats.bytes += item.metadata()?.len();
            }
        }
        Ok(stats)
    }

    pub fn clear(&self) -> Result<(), MediaError> {
        for item in std::fs::read_dir(&self.root)? {
            let item = item?;
            if item.path().extension().is_some_and(|ext| ext == "png") {
                self.delete(item.path())?;
            }
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_deletes_png_in_temp_directory() {
        let dir = std::env::temp_dir().join(format!("khapun-media-{}", rand::random::<u64>()));
        let media = MediaStore::new(&dir).unwrap();
        let (path, bytes) = media.save_png(&[255, 0, 0, 255], 1, 1).unwrap();
        assert!(bytes > 0);
        assert_eq!(media.stats().unwrap(), MediaStats { bytes, images: 1 });
        let image = read_png(&path).unwrap();
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(image.rgba, [255, 0, 0, 255]);
        assert_eq!(image.hash, image_hash(&[255, 0, 0, 255]));
        media.delete(&path).unwrap();
        assert_eq!(media.stats().unwrap().images, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_encode_leaves_no_file_behind() {
        let dir = std::env::temp_dir().join(format!("khapun-media-{}", rand::random::<u64>()));
        let media = MediaStore::new(&dir).unwrap();
        // Four bytes cannot be a 2x2 RGBA image.
        assert!(media.save_png(&[0, 0, 0, 0], 2, 2).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn decode_image_file_reads_a_real_file_and_hashes_its_bytes() {
        let dir = std::env::temp_dir().join(format!("khapun-decode-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("photo.png");
        let png = encode_png_bytes(&[10, 20, 30, 255, 40, 50, 60, 255], 2, 1).unwrap();
        std::fs::write(&path, &png).unwrap();

        let image = decode_image_file(&path).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [10, 20, 30, 255, 40, 50, 60, 255]);
        assert_eq!(image.hash, file_hash(&png));

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn decode_image_file_fails_on_undecodable_bytes_without_crashing() {
        let dir = std::env::temp_dir().join(format!("khapun-decode-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("not-an-image.heic");
        std::fs::write(&path, b"not an image").unwrap();

        assert!(decode_image_file(&path).is_none());

        std::fs::remove_dir_all(dir).unwrap();
    }
}
