mod common;

use std::cell::RefCell;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::rc::Rc;

use fatfs::{FatType, FileSystem, FormatVolumeOptions, FsOptions, StdIoWrapper};

use crate::common::{create_temp_fs, init_logger};

#[test]
fn test_rename_dir_updates_dotdot_cluster() {
    init_logger();
    for (fat_type, total_bytes) in [
        (FatType::Fat12, 2 * 1024 * 1024),
        (FatType::Fat16, 16 * 1024 * 1024),
        (FatType::Fat32, 64 * 1024 * 1024),
    ] {
        let fs = create_temp_fs(FormatVolumeOptions::new().fat_type(fat_type), total_bytes);

        let root_dir = fs.root_dir();
        root_dir.create_dir("rename-source").unwrap();
        let destination = root_dir.create_dir("rename-destination").unwrap();

        root_dir.rename("rename-source", &destination, "moved").unwrap();
        let moved = destination.open_dir("moved").unwrap();
        let moved_parent = moved.open_dir("..").unwrap();
        assert!(moved_parent.open_dir("moved").is_ok());

        destination.rename("moved", &root_dir, "moved-back").unwrap();
        let moved_back = root_dir.open_dir("moved-back").unwrap();
        let moved_back_parent = moved_back.open_dir("..").unwrap();
        assert!(moved_back_parent.open_dir("moved-back").is_ok());
    }
}

/// Storage data and, when recording, the offset and data of every write.
type RecordingState = (Cursor<Vec<u8>>, Option<Vec<(u64, Vec<u8>)>>);

/// Storage that records every write, so that a power loss can be simulated after any of them.
#[derive(Clone)]
struct RecordingDevice(Rc<RefCell<RecordingState>>);

impl Read for RecordingDevice {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().0.read(buf)
    }
}

impl Seek for RecordingDevice {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.borrow_mut().0.seek(pos)
    }
}

impl Write for RecordingDevice {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.0.borrow_mut();
        let pos = state.0.position();
        let n = state.0.write(buf)?;
        if let Some(log) = state.1.as_mut() {
            log.push((pos, buf[..n].to_vec()));
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn check_rename_survives_power_loss(src_dir: &str, src_name: &str, dst_dir: &str, dst_name: &str) {
    const CONTENT: &[u8] = b"data that must survive the rename";
    let mut storage = Cursor::new(vec![0_u8; 16 * 1024 * 1024]);
    fatfs::format_volume(
        &mut StdIoWrapper::from(&mut storage),
        FormatVolumeOptions::new().fat_type(FatType::Fat16),
    )
    .unwrap();
    let device = RecordingDevice(Rc::new(RefCell::new((storage, None))));
    let base = {
        let fs = FileSystem::new(StdIoWrapper::new(device.clone()), FsOptions::new()).unwrap();
        let root_dir = fs.root_dir();
        let src = root_dir.create_dir(src_dir).unwrap();
        let moved = src.create_dir(src_name).unwrap();
        moved.create_file("data.bin").unwrap().write_all(CONTENT).unwrap();
        let dst = root_dir.create_dir(dst_dir).unwrap();
        // record every write of the rename
        let base = device.0.borrow().0.get_ref().clone();
        device.0.borrow_mut().1 = Some(Vec::new());
        src.rename(src_name, &dst, dst_name).unwrap();
        base
    };
    let log = device.0.borrow_mut().1.take().unwrap();
    assert!(!log.is_empty());

    let src_path = format!("{}/{}", src_dir, src_name);
    let dst_path = format!("{}/{}", dst_dir, dst_name);
    // simulate a power loss after each write
    for cut in 0..=log.len() {
        let mut image = base.clone();
        for (pos, data) in &log[..cut] {
            let pos = *pos as usize;
            image[pos..pos + data.len()].copy_from_slice(data);
        }
        let fs = FileSystem::new(StdIoWrapper::new(Cursor::new(image)), FsOptions::new()).unwrap();
        let root_dir = fs.root_dir();
        let found = [&src_path, &dst_path]
            .iter()
            .filter(|path| {
                let mut buf = Vec::new();
                root_dir
                    .open_file(&format!("{}/data.bin", path))
                    .and_then(|mut f| f.read_to_end(&mut buf).map_err(|e| e.into()))
                    .is_ok()
                    && buf == CONTENT
            })
            .count();
        assert!(
            found > 0,
            "moved directory is lost after write {} of {}",
            cut,
            log.len()
        );
        if cut == log.len() {
            assert!(root_dir.open_dir(&src_path).is_err());
            let moved = root_dir.open_dir(&dst_path).unwrap();
            assert!(moved.open_dir("..").unwrap().open_dir(dst_name).is_ok());
        }
    }
}

#[test]
fn test_rename_dir_survives_power_loss() {
    init_logger();
    check_rename_survives_power_loss("TEMP", "0001", "26-12-21", "10-00-00");
}

#[test]
fn test_rename_dir_with_long_name_survives_power_loss() {
    init_logger();
    check_rename_survives_power_loss(
        "source dir",
        "session with long name",
        "destination dir",
        "moved session",
    );
}
