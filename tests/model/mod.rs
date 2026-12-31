//! A test that needs a model does nothing without it, and libtest then says `ok`. Where the
//! models are known to be there, that is a failure: `KEPT_TESTS_NEED_MODELS` is set in the CI
//! job that installs them, and in no other place.

/// Says what is missing, and returns only where that is expected.
pub fn absent(what: &str) {
    assert!(std::env::var_os("KEPT_TESTS_NEED_MODELS").is_none(), "this test did not run: {what}");
    eprintln!("NOT RUN: {what}");
}
