//! Живые проверки чтения реальных образов (путь задаётся переменными окружения).

use protewine_core::isofs::IsoFs;
use sha2::{Digest, Sha256};

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn env_path(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn list(fs: &IsoFs, ino: u64, prefix: &str) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs.readdir(ino).unwrap() {
        if entry.name == b"." || entry.name == b".." {
            continue;
        }
        let name = String::from_utf8_lossy(&entry.name).into_owned();
        names.push(format!("{prefix}{name}"));
    }
    names
}

#[test]
#[ignore]
fn reads_real_ra2_img_and_yuri_mdf() {
    let Some(ra2) = env_path("PROTEWINE_RA2_IMG") else {
        return;
    };
    let fs = IsoFs::open(&ra2).expect("open RA2 img");
    let root = list(&fs, 1, "");
    eprintln!("RA2 root: {:?}", root);
    assert!(root.iter().any(|name| name.eq_ignore_ascii_case("autorun.exe")));
    let install = fs.lookup(1, b"INSTALL").expect("lookup").expect("INSTALL dir");
    assert_eq!(install.kind, protewine_core::isofs::NodeKind::Directory);
    let children = list(&fs, install.ino, "INSTALL/");
    eprintln!("RA2 INSTALL: {:?}", children);

    if let Some(yr) = env_path("PROTEWINE_YURI_MDF") {
        let fs = IsoFs::open(&yr).expect("open YR mdf");
        let root = list(&fs, 1, "");
        eprintln!("YR root: {:?}", root);
        assert!(root.iter().any(|name| name.eq_ignore_ascii_case("autorun.exe")));
        let setup = fs.lookup(1, b"Setup.exe").expect("lookup").expect("Setup.exe");
        assert_eq!(setup.size > 100_000, true);
        let data = fs.read_file(setup.ino, 0, 64).unwrap();
        eprintln!("YR Setup.exe first bytes: {:02x?}", &data[..data.len().min(16)]);
    }
}

#[test]
#[ignore]
fn reads_cue_bin_layout() {
    let Some(cue) = env_path("PROTEWINE_CUE") else {
        return;
    };
    let fs = IsoFs::open(&cue).expect("open cue");
    let root = list(&fs, 1, "");
    eprintln!("CUE root: {:?}", root);
    assert!(!root.is_empty());
}

#[test]
#[ignore]
fn mounts_real_image_with_fuse() {
    let Some(image) = env_path("PROTEWINE_YURI_MDF") else {
        return;
    };
    let mountpoint = std::env::temp_dir().join(format!("protewine-isofs-fuse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&mountpoint);
    std::fs::create_dir_all(&mountpoint).unwrap();
    let mount_str = mountpoint.to_string_lossy().into_owned();

    protewine_core::fuse_iso::mount_image(&image, &mount_str).expect("mount image");
    let entries: Vec<String> = std::fs::read_dir(&mountpoint)
        .expect("readdir mounted")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!("mounted entries: {entries:?}");
    assert!(entries.iter().any(|name| name.eq_ignore_ascii_case("Autorun.exe")));

    let setup = std::fs::read(mountpoint.join("Setup.exe")).expect("read Setup.exe");
    eprintln!("Setup.exe size via FUSE: {}", setup.len());
    assert_eq!(&setup[..2], b"MZ");

    let meta = std::fs::metadata(mountpoint.join("Setup.exe")).unwrap();
    assert_eq!(meta.len() as usize, setup.len());

    protewine_core::fuse_iso::unmount_image(&mount_str).expect("unmount");
    assert!(!protewine_core::fuse_iso::is_mounted(&mount_str));
    let _ = std::fs::remove_dir_all(&mountpoint);
}

#[test]
#[ignore]
fn mounts_cue_image_with_fuse() {
    let Some(image) = env_path("PROTEWINE_RA2_IMG") else {
        return;
    };
    let cue_dir = std::env::temp_dir().join(format!("protewine-cue-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cue_dir);
    std::fs::create_dir_all(&cue_dir).unwrap();
    let cue_image = cue_dir.join("disc.img");
    std::fs::copy(&image, &cue_image).unwrap();
    let cue_path = cue_dir.join("disc.cue");
    std::fs::write(
        &cue_path,
        "FILE \"disc.img\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
    )
    .unwrap();

    let fs = IsoFs::open(&cue_path.to_string_lossy()).expect("open cue");
    let root = list(&fs, 1, "");
    eprintln!("CUE root entries: {:?}", &root[..root.len().min(8)]);
    assert!(root.iter().any(|name| name.eq_ignore_ascii_case("autorun.exe")));

    let mountpoint = cue_dir.join("mnt");
    std::fs::create_dir_all(&mountpoint).unwrap();
    let mount_str = mountpoint.to_string_lossy().into_owned();
    protewine_core::fuse_iso::mount_image(&cue_path.to_string_lossy(), &mount_str).expect("mount cue");
    let entries: Vec<String> = std::fs::read_dir(&mountpoint)
        .expect("readdir cue mount")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!("CUE mounted entries: {:?}", &entries[..entries.len().min(8)]);
    assert!(entries.iter().any(|name| name.eq_ignore_ascii_case("autorun.exe")));
    let _ = protewine_core::fuse_iso::unmount_image(&mount_str);
    let _ = std::fs::remove_dir_all(&cue_dir);
}

#[test]
#[ignore]
fn reads_iso_bin_cue_nrg_and_rock_ridge_zisofs() {
    let Some(iso) = env_path("PROTEWINE_TEST_ISO") else {
        return;
    };
    let fs = IsoFs::open(&iso).expect("open iso");
    let root = list(&fs, 1, "");
    eprintln!("generated ISO root: {root:?}");
    assert!(root.iter().any(|name| name == "hello.txt"));
    assert!(root.iter().any(|name| name == "link.txt"));
    let link = fs.lookup(1, b"link.txt").unwrap().unwrap();
    assert_eq!(link.kind, protewine_core::isofs::NodeKind::Symlink);
    assert_eq!(fs.readlink(link.ino).unwrap(), b"hello.txt");

    let hello = fs.lookup(1, b"hello.txt").unwrap().unwrap();
    assert_eq!(fs.read_file(hello.ino, 0, 100).unwrap(), b"hello iso world\n");

    let big = fs.lookup(1, b"big.txt").unwrap().unwrap();
    assert_eq!(big.size, 200_000);
    assert!(big.zisofs.is_some(), "big.txt should be zisofs compressed");
    let mut content = Vec::new();
    let mut offset = 0u64;
    loop {
        let chunk = fs.read_file(big.ino, offset, 65536).unwrap();
        if chunk.is_empty() {
            break;
        }
        offset += chunk.len() as u64;
        content.extend_from_slice(&chunk);
    }
    assert_eq!(content.len(), 200_000);
    let expected = "abcdefghij".repeat(20_000).into_bytes();
    assert_eq!(content, expected);

    let partial = fs.read_file(big.ino, 12_345, 50_000).unwrap();
    assert_eq!(partial, expected[12_345..62_345]);
    assert!(fs.read_file(big.ino, 0, 0).unwrap().is_empty());

    for (env, label) in [
        ("PROTEWINE_TEST_BIN", "bin"),
        ("PROTEWINE_TEST_CUE", "cue"),
        ("PROTEWINE_TEST_NRG", "nrg"),
    ] {
        let Some(path) = env_path(env) else { continue };
        let fs = IsoFs::open(&path).unwrap_or_else(|error| panic!("open {label}: {error:#}"));
        let root = list(&fs, 1, "");
        eprintln!("{label} root: {:?}", &root[..root.len().min(6)]);
        let big = fs.lookup(1, b"big.txt").unwrap().expect("big.txt");
        assert_eq!(fs.read_file(big.ino, 0, 40).unwrap(), b"abcdefghij".repeat(4));
    }
}

#[test]
#[ignore]
fn reads_joliet_cyrillic_names() {
    let Some(iso) = env_path("PROTEWINE_JOLIET_ISO") else {
        return;
    };
    let fs = IsoFs::open(&iso).expect("open joliet iso");
    let root = list(&fs, 1, "");
    eprintln!("Joliet root: {root:?}");
    assert!(root.iter().any(|name| name == "Привет мир.txt"));
    let dir = fs.lookup(1, "Папка".as_bytes()).unwrap().expect("Папка");
    let nested = list(&fs, dir.ino, "Папка/");
    eprintln!("Joliet nested: {nested:?}");
    assert!(nested.iter().any(|name| name == "Папка/файл.txt"));
}

#[test]
#[ignore]
fn reads_deep_rock_ridge_relocated_dirs() {
    let Some(iso) = env_path("PROTEWINE_DEEP_ISO") else {
        return;
    };
    let fs = IsoFs::open(&iso).expect("open deep iso");
    let mut ino = 1u64;
    for level in 1..=14 {
        let name = format!("dir{level}");
        let dir = fs
            .lookup(ino, name.as_bytes())
            .unwrap_or_else(|error| panic!("lookup {name}: {error:#}"))
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(dir.kind, protewine_core::isofs::NodeKind::Directory);
        ino = dir.ino;
    }
    let file = fs.lookup(ino, b"deep.txt").unwrap().expect("deep.txt");
    assert_eq!(fs.read_file(file.ino, 0, 100).unwrap(), b"deep rock ridge file\n");
}

#[test]
#[ignore]
fn mounts_generated_iso_with_fuse_and_symlink() {
    let Some(iso) = env_path("PROTEWINE_TEST_ISO") else {
        return;
    };
    let mountpoint = std::env::temp_dir().join(format!("protewine-isofs-gen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&mountpoint);
    std::fs::create_dir_all(&mountpoint).unwrap();
    let mount_str = mountpoint.to_string_lossy().into_owned();
    protewine_core::fuse_iso::mount_image(&iso, &mount_str).expect("mount generated iso");
    assert_eq!(std::fs::read(mountpoint.join("hello.txt")).unwrap(), b"hello iso world\n");
    assert_eq!(std::fs::read_link(mountpoint.join("link.txt")).unwrap().as_os_str(), std::ffi::OsStr::new("hello.txt"));
    let big = std::fs::read(mountpoint.join("big.txt")).unwrap();
    assert_eq!(big.len(), 200_000);
    assert_eq!(big, "abcdefghij".repeat(20_000).into_bytes());
    protewine_core::fuse_iso::unmount_image(&mount_str).expect("unmount generated iso");
    let _ = std::fs::remove_dir_all(&mountpoint);
}

#[test]
#[ignore]
fn reads_udf_iso_image() {
    let Some(iso) = env_path("PROTEWINE_UDF_ISO") else {
        return;
    };
    let fs = IsoFs::open(&iso).expect("open udf iso");
    let root = list(&fs, 1, "");
    eprintln!("UDF root: {root:?}");
    for expected in ["Crack", "autorun.inf", "setup-1.bin", "setup-2.bin", "setup.exe"] {
        assert!(root.iter().any(|name| name == expected), "missing {expected}: {root:?}");
    }

    let crack = fs.lookup(1, b"Crack").unwrap().expect("Crack dir");
    assert_eq!(crack.kind, protewine_core::isofs::NodeKind::Directory);
    let mut ino = crack.ino;
    for name in [
        "Engine",
        "Binaries",
        "ThirdParty",
        "Steamworks",
        "Steamv132",
        "Win32",
    ] {
        let dir = fs
            .lookup(ino, name.as_bytes())
            .unwrap_or_else(|error| panic!("lookup {name}: {error:#}"))
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(dir.kind, protewine_core::isofs::NodeKind::Directory);
        ino = dir.ino;
    }
    let nested = list(&fs, ino, "");
    eprintln!("UDF Win32: {nested:?}");
    assert!(nested.iter().any(|name| name == "steam_api.dll"));
    assert!(nested.iter().any(|name| name == "steam_api.ini"));

    let setup = fs.lookup(1, b"setup.exe").unwrap().expect("setup.exe");
    assert_eq!(setup.kind, protewine_core::isofs::NodeKind::File);
    assert_eq!(setup.size, 813_443);
    let full = fs.read_file(setup.ino, 0, 813_443).unwrap();
    assert_eq!(full.len(), 813_443);
    assert_eq!(&full[..2], b"MZ");
    assert_eq!(
        sha256_hex(&full),
        "6d23559c77a6d96fca9190bb57e1a981977cf90124c76d62a468b58ecb423f8c"
    );
    assert_eq!(fs.read_file(setup.ino, setup.size, 64).unwrap(), b"");
    let tail = fs.read_file(setup.ino, setup.size - 16, 64).unwrap();
    assert_eq!(tail, &full[813_443 - 16..]);

    let big = fs.lookup(1, b"setup-2.bin").unwrap().expect("setup-2.bin");
    assert_eq!(big.size, 783_188_691);
    let part = fs.read_file(big.ino, 783_188_691 - 32, 64).unwrap();
    assert_eq!(part.len(), 32);
    let middle = fs.read_file(big.ino, 400_000_000, 4096).unwrap();
    assert_eq!(middle.len(), 4096);
}

#[test]
#[ignore]
fn mounts_udf_iso_image_with_fuse() {
    let Some(iso) = env_path("PROTEWINE_UDF_ISO") else {
        return;
    };
    let mountpoint = std::env::temp_dir().join(format!("protewine-udf-fuse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&mountpoint);
    std::fs::create_dir_all(&mountpoint).unwrap();
    let mount_str = mountpoint.to_string_lossy().into_owned();

    protewine_core::fuse_iso::mount_image(&iso, &mount_str).expect("mount udf iso");
    let entries: Vec<String> = std::fs::read_dir(&mountpoint)
        .expect("readdir mounted udf")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!("UDF mounted entries: {entries:?}");
    assert!(entries.iter().any(|name| name == "setup.exe"));
    assert!(entries.iter().any(|name| name == "Crack"));

    let source = IsoFs::open(&iso).expect("open udf");
    let setup_node = source.lookup(1, b"setup.exe").expect("lookup setup.exe").expect("setup.exe");
    let expected = source
        .read_file(setup_node.ino, 0, 813_443)
        .expect("read setup.exe via isofs");
    let setup = std::fs::read(mountpoint.join("setup.exe")).expect("read setup.exe via fuse");
    assert_eq!(setup.len(), 813_443);
    assert_eq!(setup, expected);
    assert_eq!(&setup[..2], b"MZ");

    let dll_path = mountpoint.join(
        "Crack/Engine/Binaries/ThirdParty/Steamworks/Steamv132/Win32/steam_api.dll",
    );
    let meta = std::fs::metadata(&dll_path).expect("stat nested dll");
    assert_eq!(meta.len(), 1_337_348);
    let dll = std::fs::read(&dll_path).expect("read nested dll via fuse");
    assert_eq!(&dll[..2], b"MZ");
    assert_eq!(dll.len(), 1_337_348);

    protewine_core::fuse_iso::unmount_image(&mount_str).expect("unmount udf iso");
    let _ = std::fs::remove_dir_all(&mountpoint);
}

#[test]
#[ignore]
fn reads_generated_udf_iso() {
    let Some(iso) = env_path("PROTEWINE_UDF_TEST_ISO") else {
        return;
    };
    let fs = IsoFs::open(&iso).expect("open generated udf");
    let root = list(&fs, 1, "");
    eprintln!("generated UDF root: {root:?}");
    assert!(root.iter().any(|name| name == "a.txt"));
    assert!(root.iter().any(|name| name == "sub"));
    assert!(root.iter().any(|name| name == "Привет мир.txt"));

    let a = fs.lookup(1, b"a.txt").unwrap().expect("a.txt");
    assert_eq!(fs.read_file(a.ino, 0, 100).unwrap(), b"hello\n");
    let cyrillic = fs.lookup(1, "Привет мир.txt".as_bytes()).unwrap().expect("cyrillic");
    assert_eq!(fs.read_file(cyrillic.ino, 0, 100).unwrap(), b"russian\n");
    let link = fs.lookup(1, b"link.txt").unwrap().expect("link.txt");
    assert_eq!(link.kind, protewine_core::isofs::NodeKind::Symlink);
    assert_eq!(fs.readlink(link.ino).unwrap(), b"a.txt");
    let sub = fs.lookup(1, b"sub").unwrap().expect("sub");
    assert_eq!(sub.kind, protewine_core::isofs::NodeKind::Directory);
    let b = fs.lookup(sub.ino, b"b.txt").unwrap().expect("sub/b.txt");
    assert_eq!(fs.read_file(b.ino, 0, 100).unwrap(), b"world\n");
}
