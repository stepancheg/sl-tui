#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn anyhow_trim_stack_backtrace(error: &str) -> &str {
    let Some((before, _after)) = error.split_once("\nStack backtrace:\n") else {
        return error;
    };
    before.trim_end()
}

#[cfg(test)]
mod tests {
    use crate::arc_error::anyhow_util::anyhow_trim_stack_backtrace;

    #[test]
    fn test_trim_stack_backtrace() {
        let error = include_str!("error-with-stack-backtrace.txt");
        let trimmed = anyhow_trim_stack_backtrace(error);
        let last_line = trimmed.lines().last().unwrap();
        assert_eq!(
            "    2: stream error detected: unspecific protocol error detected",
            last_line
        );
    }
}
