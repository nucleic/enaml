use enaml_parser::parse_file;
use enaml_syntax::{
    AstNode, Binding, FStringField, MatchCase, ParamList, SyntaxElement, SyntaxKind, SyntaxNode,
    TypeParamList, WithStmt,
};
use std::env;
use std::path::PathBuf;

fn main() {
    let mut args = env::args().skip(1);
    let mut path = None;
    let mut typed = false;
    let mut ranges = false;
    let mut comments = false;
    let mut kind_filter = None;

    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--typed" => typed = true,
            "--ranges" => ranges = true,
            "--comments" => comments = true,
            "--kind" => kind_filter = args.next(),
            "--help" | "-h" => {
                print_help();
                return;
            }
            value if value.starts_with('-') => {
                eprintln!("unknown option: {value}");
                std::process::exit(2);
            }
            value => path = Some(PathBuf::from(value)),
        }
    }

    let Some(path) = path else {
        eprintln!("usage: enaml-cst [--typed] [--ranges] [--comments] [--kind KIND] PATH");
        std::process::exit(2);
    };
    let parsed = match parse_file(&path) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{}: {error}", path.display());
            std::process::exit(2);
        }
    };

    if comments {
        print_comments(&parsed.syntax());
    }

    if typed {
        print_typed(&parsed.syntax(), kind_filter.as_deref(), ranges);
    } else if kind_filter.is_some() {
        print_kind_filtered(&parsed.syntax(), kind_filter.as_deref(), ranges);
    } else if ranges {
        print_dump_with_ranges(&parsed.syntax(), 0);
    } else {
        print!("{}", parsed.dump());
    }
}

fn print_help() {
    println!(
        "Usage: enaml-cst [--typed] [--ranges] [--comments] [--kind KIND] PATH\n\n\
         Inspect a lossless Rowan CST for Enaml or Python source."
    );
}

fn print_comments(root: &SyntaxNode) {
    println!("COMMENTS");
    for element in root.descendants_with_tokens() {
        if let Some(token) = element.into_token()
            && token.kind() == SyntaxKind::Comment
        {
            let range = token.text_range();
            println!(
                "{}:{}-{}:{}  {:?}",
                u32::from(range.start()),
                u32::from(range.start()),
                u32::from(range.end()),
                u32::from(range.end()),
                token.text()
            );
        }
    }
}

fn print_dump_with_ranges(node: &SyntaxNode, level: usize) {
    println!(
        "{}{} [{:?}] {}",
        "  ".repeat(level),
        format!("{:?}", node.kind()),
        node.text_range(),
        node.text().to_string().replace('\n', "\\n")
    );
    for child in node.children() {
        print_dump_with_ranges(&child, level + 1);
    }
    for element in node.children_with_tokens() {
        if let SyntaxElement::Token(token) = element
            && matches!(
                token.kind(),
                SyntaxKind::Whitespace
                    | SyntaxKind::Comment
                    | SyntaxKind::Nl
                    | SyntaxKind::Newline
                    | SyntaxKind::Indent
                    | SyntaxKind::Dedent
                    | SyntaxKind::Ident
                    | SyntaxKind::Keyword
                    | SyntaxKind::Number
                    | SyntaxKind::String
            )
        {
            println!(
                "{}Token {:?} [{:?}] {:?}",
                "  ".repeat(level + 1),
                token.kind(),
                token.text_range(),
                token.text()
            );
        }
    }
}

fn print_kind_filtered(root: &SyntaxNode, kind_filter: Option<&str>, ranges: bool) {
    for node in root.descendants() {
        if kind_filter.is_some_and(|filter| format!("{:?}", node.kind()) != filter) {
            continue;
        }
        if ranges {
            println!(
                "{:?} [{:?}] {:?}",
                node.kind(),
                node.text_range(),
                node.text()
            );
        } else {
            println!("{:?} {:?}", node.kind(), node.text());
        }
    }
}

fn print_typed(root: &SyntaxNode, kind_filter: Option<&str>, ranges: bool) {
    for node in root.descendants() {
        if kind_filter.is_some_and(|filter| format!("{:?}", node.kind()) != filter) {
            continue;
        }
        match node.kind() {
            SyntaxKind::ParamList => {
                if let Some(typed) = ParamList::cast(node.clone()) {
                    print_typed_list("ParamList", &typed.syntax(), ranges);
                    for param in typed.parameters().elements() {
                        print_typed_fields("Param", param.syntax(), ranges);
                    }
                }
            }
            SyntaxKind::TypeParamList => {
                if let Some(typed) = TypeParamList::cast(node.clone()) {
                    print_typed_list("TypeParamList", typed.syntax(), ranges);
                }
            }
            SyntaxKind::WithStmt => {
                if let Some(typed) = WithStmt::cast(node.clone()) {
                    println!(
                        "WithStmt parenthesized={}{}",
                        typed.parenthesized(),
                        if ranges {
                            format!(" [{:?}]", typed.syntax().text_range())
                        } else {
                            String::new()
                        }
                    );
                    for item in typed.items().elements() {
                        print_typed_fields("WithItem", item.syntax(), ranges);
                    }
                }
            }
            SyntaxKind::Binding => {
                if let Some(typed) = Binding::cast(node.clone()) {
                    println!(
                        "Binding target={:?} operator={:?}{}",
                        typed.target(),
                        typed.operator().map(|token| token.text().to_string()),
                        if ranges {
                            format!(" [{:?}]", typed.syntax().text_range())
                        } else {
                            String::new()
                        }
                    );
                }
            }
            SyntaxKind::MatchCase => {
                if let Some(typed) = MatchCase::cast(node.clone()) {
                    println!(
                        "MatchCase pattern={:?} guard={} body={}{}",
                        typed.pattern().map(|node| format!("{:?}", node.kind())),
                        typed.guard().is_some(),
                        typed.body().is_some(),
                        if ranges {
                            format!(" [{:?}]", typed.syntax().text_range())
                        } else {
                            String::new()
                        }
                    );
                }
            }
            SyntaxKind::FStringField => {
                if let Some(typed) = FStringField::cast(node.clone()) {
                    println!(
                        "FStringField expression={} conversion={} format_spec={}{}",
                        typed.expression().is_some(),
                        typed.conversion().is_some(),
                        typed.format_spec().is_some(),
                        if ranges {
                            format!(" [{:?}]", typed.syntax().text_range())
                        } else {
                            String::new()
                        }
                    );
                }
            }
            _ => {}
        }
    }
}

fn print_typed_list(label: &str, node: &SyntaxNode, ranges: bool) {
    println!(
        "{label} trailing_comma={}{}",
        node.children_with_tokens()
            .filter_map(|element| element.into_token())
            .any(|token| token.kind() == SyntaxKind::Comma),
        if ranges {
            format!(" [{:?}]", node.text_range())
        } else {
            String::new()
        }
    );
}

fn print_typed_fields(label: &str, node: &SyntaxNode, ranges: bool) {
    println!(
        "{label} text={:?}{}",
        node.text().to_string(),
        if ranges {
            format!(" [{:?}]", node.text_range())
        } else {
            String::new()
        }
    );
}
