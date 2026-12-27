use std::{fs, process::Command};
use tempfile::tempdir;
#[test]
fn cli_flags_are_headless_and_side_effect_free() {
    let home = tempdir().unwrap();
    for flag in ["--version", "--help", "--not-a-command"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_whisper-dictate-gui"));
        cmd.env_clear();
        if let Some(paths) = std::env::var_os("LD_LIBRARY_PATH") {
            cmd.env("LD_LIBRARY_PATH", paths);
        }
        let out = cmd
            .env("HOME", home.path())
            .env("PATH", "/nonexistent")
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), flag != "--not-a-command");
        if flag == "--version" {
            assert!(String::from_utf8_lossy(&out.stdout).contains("whisper-dictate-gui"));
        }
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    }
}
