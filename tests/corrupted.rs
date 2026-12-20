//! Corrupted volumes must be reported as errors, without panicking.

use std::io::{Cursor, Read, Seek, SeekFrom};

use fatfs::{Error, FileSystem, FsOptions};

const FAT32_IMG: &str = "resources/fat32.img";

const BPB_FATS: usize = 0x10;
const BPB_TOTAL_SECTORS_32: usize = 0x20;
const BPB_SECTORS_PER_FAT_32: usize = 0x24;
const BPB_EXTENDED_FLAGS: usize = 0x28;

fn patch_u32(img: &mut [u8], pos: usize, value: u32) {
    img[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
}

fn mounts(img: Vec<u8>) -> bool {
    FileSystem::new(Cursor::new(img), FsOptions::new()).is_ok()
}

#[test]
fn test_fats_size_overflow() {
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    assert!(mounts(img.clone()));
    img[BPB_FATS] = 2;
    patch_u32(&mut img, BPB_SECTORS_PER_FAT_32, 0x8000_0000);
    assert!(!mounts(img));
}

#[test]
fn test_fat_entries_overflow() {
    // A valid but huge FAT: its size in bits doesn't fit in 32 bits
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    img[BPB_FATS] = 1;
    patch_u32(&mut img, BPB_SECTORS_PER_FAT_32, 0x0100_0000);
    patch_u32(&mut img, BPB_TOTAL_SECTORS_32, 0x0200_0000);
    assert!(mounts(img));
}

#[test]
fn test_invalid_active_fat() {
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    img[BPB_EXTENDED_FLAGS] = 0x8F;
    assert!(!mounts(img));
}

/// Position of the directory entry of `short.txt`, in the root directory
fn short_txt_pos(img: &[u8]) -> usize {
    img.chunks(32)
        .position(|entry| entry.starts_with(b"SHORT   TXT"))
        .unwrap()
        * 32
}

/// Set the cluster following the first one of `short.txt`
fn set_short_txt_next_cluster(img: &mut [u8], next: u32) {
    let entry = short_txt_pos(img);
    let cluster = usize::from(u16::from_le_bytes([img[entry + 26], img[entry + 27]]));
    let reserved_sectors = usize::from(u16::from_le_bytes([img[0x0E], img[0x0F]]));
    patch_u32(img, reserved_sectors * 512 + cluster * 4, next);
}

/// Reading `short.txt`, seeking in it and removing it must fail
fn check_short_txt_fails(mut img: Vec<u8>) {
    // Larger than a cluster, to follow the chain
    let entry = short_txt_pos(&img);
    patch_u32(&mut img, entry + 28, 1 << 20);
    let fs = FileSystem::new(Cursor::new(img), FsOptions::new()).unwrap();
    let root_dir = fs.root_dir();
    let mut content = Vec::new();
    let mut file = root_dir.open_file("short.txt").unwrap();
    assert!(file.read_to_end(&mut content).is_err());
    let mut file = root_dir.open_file("short.txt").unwrap();
    assert!(file.seek(SeekFrom::End(0)).is_err());
    assert!(root_dir.remove("short.txt").is_err());
}

#[test]
fn test_invalid_first_cluster() {
    // 0 is an empty file
    for cluster in [1_u32, 0x0FFF_FFF0, 0x4000_0000, 0xFFFF_FFFF] {
        let mut img = std::fs::read(FAT32_IMG).unwrap();
        let entry = short_txt_pos(&img);
        let cluster = cluster.to_le_bytes();
        img[entry + 20..entry + 22].copy_from_slice(&cluster[2..]);
        img[entry + 26..entry + 28].copy_from_slice(&cluster[..2]);
        check_short_txt_fails(img);
    }
}

#[test]
fn test_invalid_next_cluster() {
    for next in [1, 0x0FFF_FFF0] {
        let mut img = std::fs::read(FAT32_IMG).unwrap();
        set_short_txt_next_cluster(&mut img, next);
        check_short_txt_fails(img);
    }
}

const FAT_IMAGES: [&str; 3] = ["resources/fat12.img", "resources/fat16.img", FAT32_IMG];

/// Position of the entry of a directory, from its padded short name
fn dir_entry_pos(img: &[u8], short_name: &[u8; 11]) -> usize {
    img.chunks(32)
        .position(|entry| entry.starts_with(short_name) && entry[11] == 0x10)
        .unwrap()
        * 32
}

fn first_cluster(img: &[u8], entry: usize) -> u16 {
    u16::from_le_bytes([img[entry + 26], img[entry + 27]])
}

/// Make `very/long` start at `cluster`: opening it, or anything in it, must fail
fn check_very_long_fails(mut img: Vec<u8>, cluster: u16) {
    let entry = dir_entry_pos(&img, b"LONG       ");
    img[entry + 26..entry + 28].copy_from_slice(&cluster.to_le_bytes());
    let fs = FileSystem::new(Cursor::new(img), FsOptions::new()).unwrap();
    let root_dir = fs.root_dir();
    // Still listed
    let very = root_dir.open_dir("very").unwrap();
    assert!(very.iter().any(|e| e.unwrap().file_name() == "long"));
    for path in ["very/long", "very/long/long", "very/long/very", "very/../very/long"] {
        assert!(
            matches!(root_dir.open_dir(path), Err(Error::CorruptedFileSystem)),
            "{path}"
        );
    }
    for path in ["very/long/short.txt", "very/long/long/test.txt"] {
        assert!(
            matches!(root_dir.open_file(path), Err(Error::CorruptedFileSystem)),
            "{path}"
        );
    }
}

#[test]
fn test_dir_loop_to_root() {
    for path in FAT_IMAGES {
        // 0 is the root directory, only valid in ".." entries
        check_very_long_fails(std::fs::read(path).unwrap(), 0);
    }
    // FAT32 root directory has a cluster number too
    let img = std::fs::read(FAT32_IMG).unwrap();
    let root_cluster = u16::from_le_bytes([img[0x2C], img[0x2D]]);
    check_very_long_fails(img, root_cluster);
}

#[test]
fn test_dir_loop_to_parent() {
    for path in FAT_IMAGES {
        let img = std::fs::read(path).unwrap();
        let very = first_cluster(&img, dir_entry_pos(&img, b"VERY       "));
        check_very_long_fails(img, very);
    }
}

#[test]
fn test_dot_entries_are_not_loops() {
    for path in FAT_IMAGES {
        let img = std::fs::read(path).unwrap();
        let fs = FileSystem::new(Cursor::new(img), FsOptions::new()).unwrap();
        let root_dir = fs.root_dir();
        for dir in ["very/..", "very/../very/long", "very/long/../long", "very/./long/."] {
            assert!(root_dir.open_dir(dir).is_ok(), "{dir}");
        }
        let long = root_dir.open_dir("very/long").unwrap();
        for file in [
            "path/test.txt",
            "../long/path/test.txt",
            "../../very/long/path/test.txt",
        ] {
            assert!(long.open_file(file).is_ok(), "{file}");
        }
    }
}
