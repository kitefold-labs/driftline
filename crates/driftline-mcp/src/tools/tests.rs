use super::*;

fn object(value: &serde_json::Value) -> Option<JsonObject> {
    value.as_object().cloned()
}

#[test]
fn each_tool_checks_its_arguments_and_the_world() {
    assert_eq!(
        parse(
            QUERY,
            object(&json!({"world_id": "default", "sql": "select 1"}))
        ),
        Some(Ok(Call::Query("select 1".into())))
    );
    assert_eq!(
        parse(
            SHADOW,
            object(&json!({"world_id": "default", "seed": 3, "ticks": "9"}))
        ),
        Some(Ok(Call::Shadow { seed: 3, ticks: 9 }))
    );
    assert_eq!(
        parse(SHADOW, object(&json!({"world_id": "default", "seed": "3"}))),
        Some(Ok(Call::Shadow { seed: 3, ticks: 0 }))
    );
    assert_eq!(parse(BENCHMARK, None), Some(Ok(Call::Benchmark)));
    assert_eq!(
        parse(BENCHMARK, object(&json!({}))),
        Some(Ok(Call::Benchmark))
    );
    assert_eq!(parse("fork_sandbox", None), None);
    let Some(Err(Refused(message))) = parse(QUERY, object(&json!({"world_id": "x", "sql": ""})))
    else {
        panic!("refused");
    };
    assert_eq!(message, "no world `x`; the only world is `default`");
}

#[test]
fn the_benchmark_names_each_unsupported_argument() {
    let Some(Err(Refused(message))) = parse(
        BENCHMARK,
        object(&json!({"seed": 1, "rules_diff_toml": ""})),
    ) else {
        panic!("refused");
    };
    assert!(
        message.starts_with("seed, rules_diff_toml not supported yet"),
        "{message}"
    );
}

#[test]
fn definitions_list_the_three_tools_with_object_schemas() {
    let tools = definitions();
    let names = tools.iter().map(|t| t.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names, [QUERY, SHADOW, BENCHMARK]);
    for tool in &tools {
        assert_eq!(tool.input_schema.get("type"), Some(&json!("object")));
        assert!(tool.description.is_some());
    }
    assert_eq!(
        tools[0].input_schema["required"],
        json!(["world_id", "sql"])
    );
    assert_eq!(
        tools[1].input_schema["required"],
        json!(["world_id", "seed"])
    );
}

#[test]
fn bodies_use_decimal_strings_for_64_bit_integers() {
    let shadow = RunShadowControlResponse {
        tick: u64::MAX,
        ..Default::default()
    };
    let body: serde_json::Value = serde_json::from_str(&shadow_body(&shadow)).expect("json");
    assert_eq!(body["tick"], json!("18446744073709551615"));
    assert_eq!(body["live_genotypes"], json!(0));
    let empty = QueryPhylogenySqlResponse::default();
    assert_eq!(query_body(&empty), r#"{"columns":[],"rows":[]}"#);
}
