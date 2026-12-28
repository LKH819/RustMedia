//! Is a file an image or a video?

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// What a file is shown as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

/// Extensions opened as images.
const IMAGES: &[&str] = &[
    "jpg", "jpeg", "jfif", "jpe", "png", "webp", "gif", "bmp", "dib", "tif", "tiff", "ico", "heic", "heif", "avif", "arw", "cr2", "cr3",
    "dng", "nef", "nrw", "orf", "pef", "raf", "rw2", "srw",
];

/// Extensions opened as videos. `ts` is not here: see [`is_transport_stream`].
const VIDEOS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "flv", "f4v", "m2ts", "mts", "m2t", "mpg", "mpeg", "mpe", "m1v", "m2v",
    "mpv", "vob", "ogv", "ogm", "3gp", "3g2", "divx", "rm", "rmvb", "mxf", "dv", "wtv",
];

/// Every extension that is always of this kind, in small letters.
pub fn extensions(kind: MediaKind) -> &'static [&'static str] {
    match kind {
        MediaKind::Image => IMAGES,
        MediaKind::Video => VIDEOS,
    }
}

/// The kind of `path`, or `None` for a file this program does not open. Reads the file only when it is a `.ts`.
pub fn kind_of(path: &Path) -> Option<MediaKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let extension = extension.as_str();
    if IMAGES.contains(&extension) {
        Some(MediaKind::Image)
    } else if VIDEOS.contains(&extension) || (extension == "ts" && is_transport_stream(path)) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// The kind of a file from its name alone, for the window's thread, which must not wait for a disk. A `.ts` counts as a video:
/// a folder's list has only those that are.
pub fn kind_by_name(path: &Path) -> Option<MediaKind> {
    let is_ts = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ts"));
    if is_ts { Some(MediaKind::Video) } else { kind_of(path) }
}

/// Whether a `.ts` file is video. Most are TypeScript, so the content has to say: a transport stream has the byte 0x47 at
/// the start of every packet, 188 bytes apart, or 192 apart after 4 bytes of time code (Blu-ray, camcorders).
fn is_transport_stream(path: &Path) -> bool {
    let mut head = [0u8; 197];
    let read = File::open(path).and_then(|mut file| file.read_exact(&mut head));
    read.is_ok() && ((head[0] == 0x47 && head[188] == 0x47) || (head[4] == 0x47 && head[196] == 0x47))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_decides() {
        assert_eq!(kind_of("a.JPG".as_ref()), Some(MediaKind::Image));
        assert_eq!(kind_of("a.heic".as_ref()), Some(MediaKind::Image));
        assert_eq!(kind_of("a.mkv".as_ref()), Some(MediaKind::Video));
        assert_eq!(kind_of("a.txt".as_ref()), None);
        assert_eq!(kind_of("a".as_ref()), None);
    }

    /// What the Mac app says it opens, in Finder.
    #[test]
    fn finder_knows_the_same_files() {
        let list = include_str!("../assets/mac/Info.plist");
        let mut lists = list.split("<key>CFBundleTypeExtensions</key>").skip(1).map(|part| {
            let part = part.split("</array>").next().unwrap();
            part.split("<string>").skip(1).map(|name| name.split("</string>").next().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(lists.next().unwrap(), IMAGES);
        // (Finder goes by the name alone, and a .ts can be a video)
        assert_eq!(lists.next().unwrap(), [VIDEOS, &["ts"]].concat());
        assert_eq!(lists.next(), None);
    }

    #[test]
    fn a_ts_file_is_a_video_only_when_it_is_a_transport_stream() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let typescript = write("code.ts", "export const a = 1;\n".repeat(40).as_bytes());
        let mut packets = vec![0u8; 400];
        (packets[0], packets[188]) = (0x47, 0x47);
        let stream = write("clip.ts", &packets);
        let mut packets = vec![0u8; 400];
        (packets[4], packets[196]) = (0x47, 0x47);
        let bluray = write("bluray.ts", &packets);
        assert_eq!(kind_of(&typescript), None);
        assert_eq!(kind_of(&stream), Some(MediaKind::Video));
        assert_eq!(kind_of(&bluray), Some(MediaKind::Video));
    }
}
