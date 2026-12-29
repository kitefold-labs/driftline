use super::*;

fn parse(args: &[&str]) -> Result<Config, String> {
    parse_args(args.iter().map(|a| (*a).to_owned()))
}

#[test]
fn the_endpoint_defaults_to_the_serve_address() {
    let config = parse(&[]).expect("config");
    assert_eq!(config.endpoint.to_string(), "http://127.0.0.1:8650/");
    assert_eq!(
        config
            .endpoint
            .authority()
            .map(http::uri::Authority::port_u16),
        Some(Some(8650))
    );
}

#[test]
fn an_endpoint_flag_sets_the_url() {
    let config = parse(&["--endpoint", "http://localhost:9000"]).expect("config");
    assert_eq!(
        config
            .endpoint
            .authority()
            .map(http::uri::Authority::as_str),
        Some("localhost:9000")
    );
}

#[test]
fn usage_errors_are_reported() {
    for args in [
        &["--bogus"][..],
        &["serve"],
        &["--endpoint"],
        &["--endpoint", "a", "--endpoint", "b"],
        &["--endpoint", "not a url"],
        &["--endpoint", "https://127.0.0.1:8650"],
        &["--endpoint", "127.0.0.1:8650"],
        &["--endpoint", "/just/a/path"],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}
