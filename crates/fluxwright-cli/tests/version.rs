//! `fluxwright --version` prints the package version (it used to fail as an unexpected argument).

#[test]
fn version_flag_prints_package_version() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_fluxwright"))
        .arg("--version")
        .output()
        .expect("run fluxwright --version");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        concat!("fluxwright ", env!("CARGO_PKG_VERSION"))
    );
}
