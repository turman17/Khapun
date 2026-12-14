//! PNG image storage for clipboard entries.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ipc::MediaStats;
use crate::watcher::ImageData;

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
    Sha256::digest(rgba)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        // Screenshots are large; a fast encode keeps the copy from lagging.
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgba)?;
        writer.finish()?;
        Ok(())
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
}
