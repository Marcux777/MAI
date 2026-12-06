//! SPEC-UPD R5 e R8: cadeia de pastas conferida por inteiro e operações relativas ao descritor.

use std::fs;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mai_runtime::error::RuntimeError;
use mai_runtime::fs_anchored::{
    chain_entry_trusted, create_exclusive_tmp, create_exclusive_tmp_mode, fstatat_regular_nofollow,
    fsync_dir_fd, linkat_noreplace, open_trusted_chain, renameat_replace, unlinkat_verified,
};

/// Pasta privada (`0700`) nova, com o caminho canônico.
fn private() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    (tmp, root)
}

fn mkdir(path: &Path, mode: u32) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn euid() -> u32 {
    fs::metadata("/proc/self").unwrap().uid()
}

#[test]
fn chain_entry_trusted_table() {
    let me = 1000;
    let table: &[(u32, u32, u32, bool, &str)] = &[
        (me, 0o700, me, true, "usuário 0700"),
        (me, 0o755, me, true, "usuário 0755"),
        (me, 0o40755, me, true, "usuário, com os bits de tipo"),
        (0, 0o755, me, true, "root 0755"),
        (0, 0o555, me, true, "root 0555 (a raiz)"),
        (0, 0o1777, me, true, "root 1777 sticky (/tmp)"),
        (0, 0o1775, me, true, "root 1775 sticky"),
        (0, 0o2755, me, true, "root setgid sem escrita de grupo"),
        (0, 0o775, me, false, "root com escrita de grupo"),
        (0, 0o777, me, false, "root 0777 sem sticky"),
        (0, 0o757, me, false, "root com escrita de outros"),
        (0, 0o770, me, false, "root, grupo escreve"),
        (me, 0o1777, me, false, "usuário 1777: sticky do usuário não vale"),
        (me, 0o775, me, false, "usuário com escrita de grupo"),
        (me, 0o757, me, false, "usuário com escrita de outros"),
        (1001, 0o755, me, false, "outro dono"),
        (1001, 0o700, me, false, "outro dono, privada"),
        (1001, 0o1777, me, false, "outro dono, sticky"),
        (0, 0o755, 0, true, "rodando como root: root 0755"),
        (1000, 0o755, 0, false, "rodando como root: dono comum"),
    ];
    for (uid, mode, euid, expected, why) in table {
        assert_eq!(chain_entry_trusted(*uid, *mode, *euid), *expected, "{why}");
    }
}

#[test]
fn open_trusted_chain_accepts_a_private_chain_and_returns_the_directory() {
    let (_tmp, root) = private();
    let dir = root.join("opt");
    mkdir(&dir, 0o755);
    fs::write(dir.join("marca"), b"x").unwrap();
    let fd = open_trusted_chain(&dir).unwrap();
    // O descritor aponta para a pasta pedida.
    assert!(fstatat_regular_nofollow(fd.as_raw_fd(), "marca").is_ok());
}

#[test]
fn open_trusted_chain_refuses_a_group_writable_ancestor() {
    let (_tmp, root) = private();
    let loose = root.join("solta");
    mkdir(&loose, 0o775);
    let inner = loose.join("opt");
    mkdir(&inner, 0o700);
    assert!(matches!(open_trusted_chain(&inner), Err(RuntimeError::UntrustedDir)));
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(open_trusted_chain(&inner).is_ok(), "sem a escrita de grupo, passa");
}

#[test]
fn open_trusted_chain_refuses_other_writable_and_user_owned_sticky_ancestors() {
    let (_tmp, root) = private();
    for (name, mode) in [("outros", 0o757), ("sticky", 0o1777)] {
        let ancestor = root.join(name);
        mkdir(&ancestor, mode);
        let inner = ancestor.join("opt");
        fs::create_dir(&inner).unwrap();
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(open_trusted_chain(&inner), Err(RuntimeError::UntrustedDir)), "{name}");
    }
}

#[test]
fn open_trusted_chain_refuses_the_final_directory_with_group_write() {
    let (_tmp, root) = private();
    let dir = root.join("opt");
    mkdir(&dir, 0o775);
    assert!(matches!(open_trusted_chain(&dir), Err(RuntimeError::UntrustedDir)));
}

#[test]
fn open_trusted_chain_refuses_symlinks_missing_and_non_absolute_paths() {
    let (_tmp, root) = private();
    let real = root.join("real");
    mkdir(&real, 0o700);
    let link = root.join("link");
    symlink(&real, &link).unwrap();
    assert!(open_trusted_chain(&link).is_err(), "o último componente é um link");
    mkdir(&real.join("opt"), 0o700);
    assert!(open_trusted_chain(&link.join("opt")).is_err(), "um ancestral é um link");
    assert!(matches!(open_trusted_chain(&root.join("falta")), Err(RuntimeError::NotFound)));
    assert!(open_trusted_chain(Path::new("relativo/opt")).is_err());
    assert!(open_trusted_chain(&real.join("..").join("real")).is_err(), "`..` não é aceito");
    assert!(open_trusted_chain(&real.join(".").join("opt")).is_err(), "`.` não é aceito");
    let file = root.join("arquivo");
    fs::write(&file, b"x").unwrap();
    assert!(open_trusted_chain(&file).is_err(), "não é pasta");
}

#[test]
fn open_trusted_chain_descriptor_is_close_on_exec() {
    let (_tmp, root) = private();
    let fd = open_trusted_chain(&root).unwrap();
    assert!(cloexec(&fd), "o descritor da pasta não pode vazar para o processo novo do `exec`");
}

/// `FD_CLOEXEC` lido de `/proc/self/fdinfo`: `flags` em octal, com `O_CLOEXEC` = 02000000.
fn cloexec(fd: &OwnedFd) -> bool {
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())).unwrap();
    let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).unwrap().trim();
    u32::from_str_radix(flags, 8).unwrap() & 0o2000000 != 0
}

#[test]
fn exclusive_tmp_with_mode_is_created_private_without_an_open_window() {
    let (_tmp, root) = private();
    let dir = fs::File::open(&root).unwrap();
    let (file, ident) = create_exclusive_tmp_mode(dir.as_raw_fd(), ".a.part", 0o600).unwrap();
    // Logo na criação, antes de qualquer chmod: já nasce 0600.
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(ident.ino, fs::metadata(root.join(".a.part")).unwrap().ino());
    // Exclusivo: um segundo igual falha.
    assert!(matches!(
        create_exclusive_tmp_mode(dir.as_raw_fd(), ".a.part", 0o600),
        Err(RuntimeError::AlreadyExists)
    ));
    // O ajudante antigo segue com 0644 (outros usos não mudam).
    let (old, _) = create_exclusive_tmp(dir.as_raw_fd(), ".b.part").unwrap();
    assert_eq!(old.metadata().unwrap().permissions().mode() & 0o777, 0o644);
}

#[test]
fn linkat_noreplace_links_the_same_inode_and_never_replaces() {
    let (_tmp, root) = private();
    fs::write(root.join("atual"), b"velho").unwrap();
    fs::write(root.join("outro"), b"outro").unwrap();
    let dir = fs::File::open(&root).unwrap();
    let fd = dir.as_raw_fd();
    linkat_noreplace(fd, "atual", fd, "anterior").unwrap();
    assert_eq!(fs::metadata(root.join("atual")).unwrap().ino(), fs::metadata(root.join("anterior")).unwrap().ino());
    assert_eq!(fs::read(root.join("anterior")).unwrap(), b"velho");
    assert!(matches!(linkat_noreplace(fd, "atual", fd, "outro"), Err(RuntimeError::AlreadyExists)));
    assert_eq!(fs::read(root.join("outro")).unwrap(), b"outro", "o destino existente não muda");
    assert!(linkat_noreplace(fd, "falta", fd, "novo").is_err());
}

#[test]
fn renameat_replace_replaces_the_destination_atomically() {
    let (_tmp, root) = private();
    fs::write(root.join("atual"), b"velho").unwrap();
    fs::write(root.join(".novo.part"), b"novo").unwrap();
    let new_ino = fs::metadata(root.join(".novo.part")).unwrap().ino();
    let dir = fs::File::open(&root).unwrap();
    let fd = dir.as_raw_fd();
    renameat_replace(fd, ".novo.part", fd, "atual").unwrap();
    assert_eq!(fs::read(root.join("atual")).unwrap(), b"novo");
    assert_eq!(fs::metadata(root.join("atual")).unwrap().ino(), new_ino);
    assert!(!root.join(".novo.part").exists());
    assert!(renameat_replace(fd, "falta", fd, "atual").is_err());
    assert_eq!(fs::read(root.join("atual")).unwrap(), b"novo", "falha não toca o destino");
}

#[test]
fn fsync_dir_and_verified_unlink_work_on_the_descriptor() {
    let (_tmp, root) = private();
    fs::write(root.join("a"), b"x").unwrap();
    let dir = fs::File::open(&root).unwrap();
    fsync_dir_fd(dir.as_raw_fd()).unwrap();
    let id = fstatat_regular_nofollow(dir.as_raw_fd(), "a").unwrap();
    assert!(matches!(
        unlinkat_verified(dir.as_raw_fd(), "a", id.dev, id.ino + 1),
        Err(RuntimeError::UnexpectedConcurrentInodeChange)
    ));
    unlinkat_verified(dir.as_raw_fd(), "a", id.dev, id.ino).unwrap();
    assert!(!root.join("a").exists());
    let _ = euid();
}
