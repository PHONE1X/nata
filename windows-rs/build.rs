use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-env-changed=RC");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let compiler = env::var_os("RC")
        .unwrap_or_else(|| if cfg!(windows) { "rc.exe" } else { "llvm-rc" }.into());
    let gnu = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "gnu";
    let res = out.join(if gnu { "app.o" } else { "app.res" });
    let mut cmd = if gnu {
        let mut c = Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()));
        c.args(["-O", "coff", "app.rc", "-o"]);
        c.arg(&res);
        c
    } else {
        let mut c = Command::new(compiler);
        c.arg("/fo").arg(&res).arg("app.rc");
        c
    };
    assert!(
        cmd.current_dir("assets")
            .status()
            .expect("Windows SDK rc.exe or llvm-rc")
            .success()
    );
    println!("cargo:rustc-link-arg-bin=nata-windows={}", res.display());
}
