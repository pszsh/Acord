use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    struct Node {
        id: u64,
    }

    fn nodes() -> Kind<Node> {
        KindBuilder::<Node>::new("node").field("id", |n| n.id as f64).build()
    }

    fn node_id(v: &Value) -> Option<u64> {
        match v {
            Value::Object(object) => object.borrow::<Node>().map(|n| n.id),
            _ => None,
        }
    }

    #[test]
    fn an_object_round_trips_as_the_same_object() {
        let made = nodes().object(Node { id: 42 });
        let mut i = Interpreter::new();
        i.set_var("t", Value::Object(made.clone()));
        let back = i.eval("t").unwrap();
        let other = nodes().object(Node { id: 42 });
        assert_eq!(
            match back {
                Value::Object(object) => (object.same(&made), object.same(&other)),
                _ => panic!("expected an object"),
            },
            (true, false),
        );
    }

    #[test]
    fn an_extension_function_is_called_from_cordial_with_an_object() {
        use std::cell::Cell;
        use std::rc::Rc;
        let calls = Rc::new(Cell::new(0));
        let calls_h = Rc::clone(&calls);
        let mut i = Interpreter::new();
        i.extend(Extension::new("scene").values("scene_update", move |_interp, args, _depth| {
            calls_h.set(calls_h.get() + 1);
            match args.first().and_then(node_id) {
                Some(id) => Ok(Value::Str(format!("updated node#{id}"))),
                None => Err("scene_update(node)".into()),
            }
        }))
        .unwrap();
        i.set_var("t1", nodes().make(Node { id: 7 }));
        let r = i.eval("scene_update(t1)").map(|v| v.display());
        let refused = i.eval("scene_update(7)").map(|v| v.display()).map_err(|e| e.to_string());
        assert_eq!((r, refused, calls.get()), (Ok("updated node#7".to_string()), Err("scene_update(node)".to_string()), 2));
    }

    #[test]
    fn call_invokes_user_fn_by_name_with_values() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        let r = i.call("add", &[Value::Number(3.0), Value::Number(4.0)]).unwrap();
        assert_eq!(r.display(), "7");
    }

    #[test]
    fn a_function_called_by_name_reads_the_variable_its_program_bound_whatever_its_name() {
        let read = |name: &str| {
            let mut i = Interpreter::new();
            i.exec(&format!("let {name} = 5\nfn g(x) {{\n    return {name} + x\n}}")).expect("the program runs");
            i.call("g", &[Value::Number(1.0)]).map(|v| v.display())
        };
        assert_eq!([read("k"), read("__call_arg_0")], [Ok("6".to_string()), Ok("6".to_string())]);
    }

    #[test]
    fn call_passes_an_object_through_a_user_fn() {
        let mut i = Interpreter::new();
        i.exec("fn pass(x) {\n    return x\n}").unwrap();
        let r = i.call("pass", &[nodes().make(Node { id: 9 })]).unwrap();
        assert_eq!(node_id(&r), Some(9));
    }

    #[test]
    fn host_driven_loop_round_trip() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let scene_log: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
        let log_h = Rc::clone(&scene_log);
        let mut i = Interpreter::new();
        i.extend(Extension::new("scene").values("emit", move |_interp, args, _depth| match args.first().and_then(node_id) {
            Some(id) => {
                log_h.borrow_mut().push(id);
                Ok(Value::Void)
            }
            None => Err("emit(node)".into()),
        }))
        .unwrap();
        i.exec("fn step(handle) {\n    emit(handle)\n    return handle\n}").unwrap();
        for id in 0..3u64 {
            i.call("step", &[nodes().make(Node { id })]).unwrap();
        }
        assert_eq!(*scene_log.borrow(), vec![0, 1, 2]);
    }
