//! A Finder/Explorer image-file copy end to end: classify the path list,
//! decode the real file, save the PNG `media.rs` uses for preview/paste.
//! No fakes here (unlike the unit tests): this is the actual `image` crate
//! decoding an actual JPEG from disk, in a temp dir.

use khapun_lib::classify::{self, Classification};
use khapun_lib::media::{self, MediaStore};

#[test]
fn a_copied_jpeg_file_is_classified_decoded_and_saved_as_a_png() {
    let dir = std::env::temp_dir().join(format!(
        "khapun-image-files-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let jpeg_path = dir.join("photo.jpg");

    // A real JPEG, encoded with the `image` crate itself rather than hand
    // rolled bytes, then read back exactly as the watcher would read a file
    // copied in Finder.
    image::RgbImage::from_fn(4, 3, |x, y| {
        image::Rgb([(x * 50) as u8, (y * 50) as u8, 128])
    })
    .save(&jpeg_path)
    .unwrap();

    let classification = classify::classify_paths(vec![jpeg_path.clone()]);
    assert_eq!(
        classification,
        Classification::ImageFiles(vec![jpeg_path.clone()])
    );

    let decoded = media::decode_image_file(&jpeg_path).expect("a real JPEG decodes");
    assert_eq!((decoded.width, decoded.height), (4, 3));
    assert_eq!(decoded.rgba.len(), 4 * 3 * 4);
    assert_eq!(
        decoded.hash,
        media::file_hash(&std::fs::read(&jpeg_path).unwrap())
    );

    let media_dir = dir.join("media");
    let store = MediaStore::new(&media_dir).unwrap();
    let (png_path, bytes) = store
        .save_png(&decoded.rgba, decoded.width, decoded.height)
        .unwrap();
    assert!(bytes > 0);
    assert!(png_path.starts_with(&media_dir));

    let round_tripped = media::read_png(&png_path).unwrap();
    assert_eq!(round_tripped.rgba, decoded.rgba);
    assert_eq!((round_tripped.width, round_tripped.height), (4, 3));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_the_image_crate_cannot_decode_does_not_panic() {
    let dir = std::env::temp_dir().join(format!(
        "khapun-image-files-bad-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("not-a-photo.heic");
    std::fs::write(&path, b"this is not image data").unwrap();

    assert_eq!(
        classify::classify_paths(vec![path.clone()]),
        Classification::ImageFiles(vec![path.clone()])
    );
    assert!(media::decode_image_file(&path).is_none());

    std::fs::remove_dir_all(&dir).unwrap();
}
