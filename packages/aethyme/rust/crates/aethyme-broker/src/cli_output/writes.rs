//! Writing lines and counting them.

use super::*;

pub(crate) fn exit_code_after_output(before: OutputSnapshot, code: u8) -> u8 {
    if code == crate::exit_status::SUCCESS && failed_since(before) {
        crate::exit_status::ENVIRONMENT
    } else {
        code
    }
}

fn write_line_to(writer: &mut impl Write, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub(crate) fn write_line_and_record(writer: &mut impl Write, line: &str) {
    let bytes = line.len() as u64 + 1;
    if write_line_to(writer, line).is_ok() {
        record_success(bytes);
    } else {
        record_failure();
    }
}

pub(crate) fn write_line(line: &str) {
    write_line_and_record(&mut io::stdout().lock(), line);
}
