use std::num::NonZeroU16;

/// `vt100::Parser::new` takes non-zero rows and cols.
pub(crate) fn new_parser(rows: u16, cols: u16, scrollback: usize) -> vt100::Parser {
    let rows = NonZeroU16::new(rows).unwrap();
    let cols = NonZeroU16::new(cols).unwrap();
    vt100::Parser::new(rows, cols, scrollback)
}

#[test]
fn test_full_line_then_crlf() {
    let mut parser = new_parser(2, 5, 1000);

    parser.process(b"abcde");
    // Five columns filled. The cursor sits one past the last cell.
    assert_eq!((0, 5), parser.screen().cursor_position());

    parser.process(b"\r\nfghij");
    let mut rows = parser.screen().rows(0, 5);
    assert_eq!("abcde", rows.next().unwrap());
    assert_eq!("fghij", rows.next().unwrap());
    assert_eq!((1, 5), parser.screen().cursor_position());
}
