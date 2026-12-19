#![cfg(feature = "macros")]
use convee::prelude::*;

#[step]
fn div(x: u32, y: u32) -> Result<u32, &'static str> {
    x.checked_div(y).ok_or("zero")
}

#[step]
fn text(value: u32) -> String {
    value.to_string()
}

struct Guest;

impl Guest {
    export_steps! {
        fn hello() -> i32 = step(|()| 1);
        fn label(value:u32)->String = text.with_plugin(plugin().on_input(|i:u32|i+1));
        try fn divide(a:u32,b:u32) -> Result<u32,&'static str> = div;
        fn undeclared(a:u32,b:u32) -> u32 = div;
        try fn cleanup(a:u32,b:u32) -> Result<u32,&'static str> = div.with_plugin(plugin().on_finally(||panic!("bad cleanup")));
        try fn trapped(a:u32,b:u32) -> Result<u32,&'static str> = div.with_plugin(plugin().on_input(|_:(u32,u32)| ->(u32,u32){panic!("input")}));
    }
}

#[test]
fn guest_maps_only_declared_domain_errors_to_the_abi() {
    assert_eq!(Guest::hello(), 1);
    assert_eq!(Guest::label(3), "4");
    assert_eq!(Guest::divide(6, 2), Ok(3));
    assert_eq!(Guest::divide(1, 0), Err("zero"));
    assert_eq!(Guest::undeclared(6, 3), 2);
    assert!(std::panic::catch_unwind(|| Guest::undeclared(1, 0)).is_err());
    assert!(std::panic::catch_unwind(|| Guest::trapped(1, 0)).is_err());
    for y in [0, 1] {
        assert!(std::panic::catch_unwind(|| Guest::cleanup(1, y)).is_err());
    }
}
