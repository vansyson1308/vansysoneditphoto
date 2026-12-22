use serde_json::json;

use super::*;
use crate::photo::record::Map;

fn ground(f: impl Fn(&Ground)) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 80, "height": 60})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    f(&Ground::new("t", &s, &doc, &doc, None).unwrap());
}

fn eval(g: &Ground, v: Value) -> Vec<f32> {
    g.eval("t", &parse("t", &v).unwrap(), 0).unwrap()
}

#[test]
fn shapes_cover_what_they_say() {
    ground(|g| {
        let at = |m: &[f32], x: usize, y: usize| m[y * 80 + x];
        let m = eval(g, json!({"box": [10, 10, 20.5, 20]}));
        assert_eq!((at(&m, 9, 15), at(&m, 10, 15), at(&m, 30, 15), at(&m, 31, 15)), (0.0, 1.0, 0.5, 0.0));
        let m = eval(g, json!({"ellipse": [10, 10, 40, 20]}));
        assert!(at(&m, 30, 20) == 1.0 && at(&m, 11, 11) == 0.0);
        assert!((m.iter().sum::<f32>() - std::f32::consts::PI * 200.0).abs() < 12.0);
        let m = eval(g, json!({"gradient": {"from": [20, 0], "to": [60, 0]}}));
        assert!(at(&m, 5, 5) == 1.0 && at(&m, 75, 5) == 0.0 && (at(&m, 40, 5) - 0.5).abs() < 0.03);
        let m = eval(g, json!({"radial": {"center": [40, 30], "inner": 5, "outer": "25%"}}));
        assert!(at(&m, 40, 30) == 1.0 && at(&m, 40, 55) == 0.0);
        let m = eval(g, json!({"stroke": {"points": [[10, 10], [60, 10]], "size": 6}}));
        assert!(at(&m, 30, 11) == 1.0 && at(&m, 30, 15) == 0.0 && at(&m, 70, 10) == 0.0);
        let m = eval(g, json!({"light": [90, 100]}));
        assert!(m.iter().all(|v| *v > 0.99), "a white canvas is light");
        assert!(eval(g, json!({"light": [0, 50]})).iter().all(|v| *v == 0.0));
        assert!(eval(g, json!({"color": "#ff0000"})).iter().all(|v| *v < 0.01));
    });
}

#[test]
fn combining_and_modifying() {
    ground(|g| {
        let sum = |m: Vec<f32>| m.iter().sum::<f32>();
        let (a, b) = (json!({"box": [0, 0, 40, 60]}), json!({"box": [20, 0, 40, 60]}));
        assert_eq!(sum(eval(g, json!({"all": [a, b]}))), 20.0 * 60.0);
        assert_eq!(sum(eval(g, json!({"any": [a, b]}))), 60.0 * 60.0);
        assert_eq!(sum(eval(g, json!({"subtract": [a, b]}))), 20.0 * 60.0);
        assert_eq!(sum(eval(g, json!({"box": [0, 0, 40, 60], "invert": true}))), 40.0 * 60.0);
        assert_eq!(sum(eval(g, json!({"box": [0, 0, 40, 60], "density": 0.5}))), 20.0 * 60.0);
        assert!(sum(eval(g, json!({"box": [20, 20, 20, 20], "grow": 3}))) > 500.0);
        assert!(sum(eval(g, json!({"box": [20, 20, 20, 20], "grow": -3}))) < 300.0);
        for f in [2.0, 10.0] {
            let m = eval(g, json!({"box": [0, 0, 40, 60], "feather": f}));
            let edge = (0..80).filter(|x| (0.02..0.98).contains(&m[30 * 80 + x])).count() as f64;
            assert!((f * 1.4..=f * 3.0).contains(&edge), "feather {f}: {edge} soft pixels");
        }
    });
}

#[test]
fn expressions_round_trip_and_move() {
    let v = json!({"all": [{"polygon": [[1.0, 2.0], [30.0, 2.0], [30.0, 30.0]]}, {"color": {"at": [4.0, 5.0]}, "range": 20.0}, {"light": [10.0, 60.0], "falloff": 5.0, "invert": true}], "feather": "2%", "density": 0.5});
    assert_eq!(parse("t", &v).unwrap().json(), v);
    let m = mapped(&v, &Map([1.0, 0.0, 10.0, 0.0, 1.0, 20.0]));
    assert_eq!(m["all"][0]["polygon"][0], json!([11.0, 22.0]));
    assert_eq!(m["all"][1]["color"]["at"], json!([14.0, 25.0]));
    assert_eq!(from_fractions(&json!({"box": [0.5, 0.5, 0.25, 0.5]}), 200.0, 100.0), json!({"box": [100.0, 50.0, 50.0, 50.0]}));
}

#[test]
fn bad_expressions_are_refused() {
    let mut deep = json!({"whole": true});
    for _ in 0..40 {
        deep = json!({"all": [deep]});
    }
    let many = json!({"any": vec![json!({"whole": true}); 100]});
    for v in [
        json!(null),
        json!([]),
        json!({}),
        json!({"box": [1, 2, 3]}),
        json!({"box": [0, 0, -1, 5]}),
        json!({"box": [0, 0, 1, 1], "ellipse": [0, 0, 1, 1]}),
        json!({"box": [0, 0, 1, 1], "fether": 3}),
        json!({"box": [0, 0, 1, 1], "feather": -3}),
        json!({"box": [0, 0, 1, 1], "feather": "200%"}),
        json!({"box": [0, 0, 1e30, 1]}),
        json!({"light": [60, 10]}),
        json!({"light": [0, 300]}),
        json!({"color": "red"}),
        json!({"color": "#ggg000"}),
        json!({"color": "#đđ"}),
        json!({"gradient": {"from": [1, 1], "to": [1, 1]}}),
        json!({"whole": false}),
        json!({"subtract": [{"whole": true}]}),
        json!({"polygon": [[0, 0], [1, 1]]}),
        json!({"stroke": {"points": [], "size": 3}}),
        json!({"element": ""}),
        json!({"layerMask": -4}),
        json!({"whole": true, "density": 3}),
        deep,
        many,
    ] {
        assert!(check("t", &v).is_err(), "{v}");
    }
}
