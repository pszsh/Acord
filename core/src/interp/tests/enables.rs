use crate::interp::*;

#[test]
fn whole_numbers_are_on_until_a_program_turns_them_off() {
    let mut i = Interpreter::new();
    assert!(i.enabled("i64"));
    i.exec("enable f64").expect("enable f64 runs");
    assert_eq!((i.enabled("i64"), i.enabled("f64")), (false, true));
}

#[test]
fn disabling_the_default_enables_its_pair() {
    let mut i = Interpreter::new();
    i.exec("disable i64").expect("disable i64 runs");
    assert_eq!((i.enabled("i64"), i.enabled("f64")), (false, true));
    i.exec("disable f64").expect("disable f64 runs");
    assert_eq!((i.enabled("i64"), i.enabled("f64")), (true, false));
}

#[test]
fn a_zero_has_no_sign_until_enable_f64_asks_for_ieee_floats() {
    let read = |i: &mut Interpreter, e: &str| i.eval(e).map(|v| v.display()).expect("the expression runs");
    let observed = |i: &mut Interpreter| (read(i, "copysign(1, -6 % 3)"), read(i, "atan2(0 * -1, -1) > 0"), read(i, "(0 * -1) ^ -1"));
    let mut i = Interpreter::new();
    assert_eq!(observed(&mut i), ("1".to_string(), "true".to_string(), "inf".to_string()));
    i.exec("enable f64").expect("enable f64 runs");
    assert_eq!(observed(&mut i), ("-1".to_string(), "false".to_string(), "-inf".to_string()));
}

#[test]
fn an_enable_that_does_not_exist_is_refused_by_name() {
    let mut i = Interpreter::new();
    let refused = i.exec("enable warp").map_err(|d| d.message);
    assert_eq!(refused.map(|_| ()), Err("there is nothing called 'warp' to enable".to_string()));
}

fn shown(doc: &str) -> Vec<String> {
    let result = crate::eval::evaluate_document(doc);
    assert_eq!(result.errors.len(), 0, "{:?}", result.errors);
    result.results.into_iter().map(|r| r.result).collect()
}

#[test]
fn an_enable_shows_what_it_does_and_whether_it_is_on() {
    let i64_info = crate::interp::enables::ENABLES[crate::interp::enables::I64].info;
    let f64_info = crate::interp::enables::ENABLES[crate::interp::enables::F64].info;
    assert_eq!(
        shown("/= enable i64\n/= enable f64"),
        vec![format!("Info: Default. {i64_info}\n\nActive: true"), format!("Info: {f64_info}\n\nActive: false")],
    );
    assert_eq!(shown("enable f64\n/= enable i64"), vec![format!("Info: Default. {i64_info}\n\nActive: false")]);
}

#[test]
fn a_feature_is_turned_on_by_enable_and_refused_by_use() {
    assert_eq!(shown("enable spice\n/= 22nF"), vec!["22nF".to_string()]);
    let mut i = Interpreter::new();
    let refused = i.exec("use spice").map_err(|d| d.message);
    assert_eq!(refused.map(|_| ()), Err("'spice' is turned on with `enable spice`, not `use`".to_string()));
}

#[test]
fn every_name_of_an_enable_turns_on_the_same_switch() {
    for name in ["bignum", "complex", "dashu"] {
        let mut i = Interpreter::new();
        i.exec(&format!("enable {name}")).expect("the enable runs");
        assert_eq!((name, i.enabled("bignum")), (name, true));
    }
    let mut i = Interpreter::new();
    i.exec("enable SI").expect("the enable runs");
    assert!(!i.enabled("bignum"));
}

#[test]
fn a_lexer_feature_is_on_for_the_rest_of_its_own_chunk() {
    let mut i = Interpreter::new();
    let on = i.exec("enable spice\nlet c = 22nF").map(|_| i.eval("c").expect("c is bound").display());
    assert_eq!(on.map_err(|d| d.message), Ok("22nF".to_string()));
    let mut j = Interpreter::new();
    assert_eq!(j.exec("let c = 22nF").map(|_| ()).map_err(|d| d.message), Err("undefined variable 'nF'".to_string()));
}

#[test]
fn a_variable_called_enable_is_still_a_variable() {
    let mut i = Interpreter::new();
    i.exec("let enable = 3").expect("the binding runs");
    assert_eq!(i.eval("enable + 1").expect("the sum runs").display(), "4");
}
