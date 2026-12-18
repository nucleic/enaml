use enaml_formatter::format;

#[test]
fn formatter_invariants_hold_for_fuzz_regressions() {
    for source in [
        "",
        "# comment",
        "value=1",
        "def f(value: int=1,*args,**kwargs)->None: pass\n",
        "enamldef Main(Window):\n    text<<model.title\n    clicked::\n        self.close()\n",
        "a[::2]\n",
        "f'{value + 1}'\n",
        "\u{feff}value=1\r\n",
    ] {
        let source = source.trim_start_matches('\u{feff}');
        let Ok(formatted) = format(source) else {
            continue;
        };
        assert!(!enaml_parser::parse(&formatted).has_errors());
        assert_eq!(format(&formatted).unwrap(), formatted);
    }
}
