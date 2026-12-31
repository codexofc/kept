//! Pooling is read from the model and tested: mean-pooling a `cls` model silently
//! costs fourteen points of recall.

use kept::pooling::{pool, Pooling};

#[test]
fn cls_pooling_takes_the_first_token() {
    assert_eq!(pool(&[1.0, 2.0, 3.0, 9.0, 9.0, 9.0], 3, Pooling::Cls), vec![1.0, 2.0, 3.0]);
}

#[test]
fn mean_pooling_averages_the_tokens() {
    assert_eq!(pool(&[0.0, 0.0, 0.0, 2.0, 4.0, 6.0], 3, Pooling::Mean), vec![1.0, 2.0, 3.0]);
}

#[test]
fn pooling_is_read_from_the_model_configuration() {
    let conf = r#"{"pooling_mode_cls_token": true, "pooling_mode_mean_tokens": false}"#;
    assert_eq!(Pooling::from_config(conf).unwrap(), Pooling::Cls);
}

#[test]
fn mean_pooling_is_read_from_the_model_configuration() {
    let conf = r#"{"pooling_mode_cls_token": false, "pooling_mode_mean_tokens": true}"#;
    assert_eq!(Pooling::from_config(conf).unwrap(), Pooling::Mean);
}

#[test]
fn an_unknown_pooling_configuration_is_refused() {
    assert!(Pooling::from_config(r#"{"pooling_mode_lasttoken": true}"#).is_err());
}
