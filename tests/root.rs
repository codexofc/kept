//! No test can fall on the real memory of whoever runs it.
use std::process::Command;

#[test]
fn the_default_memory_is_refused_to_a_test() {
    let home = std::env::temp_dir().join(format!("kept-root-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".kept")).unwrap();
    std::fs::write(home.join(".kept/root"), home.join("notes").to_str().unwrap()).unwrap();
    let status = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kept"));
        c.arg("status").env("HOME", &home).env_remove("KEPT_ROOT");
        c
    };
    // As cargo starts this test, and what it starts in turn.
    let out = status().output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("KEPT_ROOT is not set"), "{said}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("notes"));
    let refused = std::panic::catch_unwind(|| std::env::var_os("KEPT_ROOT").is_none().then(kept::paths::root));
    assert!(std::env::var_os("KEPT_ROOT").is_some() || refused.is_err(), "from the library as well");
    // A user has no such variable.
    let out = status().env_remove("KEPT_NO_DEFAULT_ROOT").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("root: {}", home.join("notes").display())));
    std::fs::remove_dir_all(&home).unwrap();
}
