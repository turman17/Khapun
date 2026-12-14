//! PNG image storage for clipboard entries.

use std::path::{Path, PathBuf};

use crate::ipc::MediaStats;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("media storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not encode clipboard image")]
    Png(#[from] png::EncodingError),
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
    pub fn save_png(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(PathBuf, u64), MediaError> {
        let id = format!("{}-{}", std::process::id(), rand::random::<u64>());
        let path = self.root.join(format!("{id}.png"));
        let file = std::fs::File::create(&path)?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgba)?;
        drop(writer);
        let bytes = std::fs::metadata(&path)?.len();
        Ok((path, bytes))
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
        media.delete(&path).unwrap();
        assert_eq!(media.stats().unwrap().images, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
