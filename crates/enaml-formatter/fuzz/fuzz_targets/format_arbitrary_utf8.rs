#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(formatted) = enaml_formatter::format(source) else {
        return;
    };

    assert!(!enaml_parser::parse(&formatted).has_errors());
    assert_eq!(
        enaml_formatter::format(&formatted).expect("formatted input should stay valid"),
        formatted
    );
});
