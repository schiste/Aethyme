use super::measure;

#[test]
fn rust_shape_methods_nested_items_and_tests() {
    let shape = measure(
        r#"// header
fn f(){ fn inner(){} let _ = || 2; }
impl S {fn method(&self) {}}
mod m { pub fn other(){} }
trait T {fn required(); fn defaulted() {}}
#[cfg(unix)] fn conditional(){}
#[test] fn check(){}
#[cfg(test)]
mod tests {fn helper(){}}
macro_rules! example { () => {fn generated(){}} }
/* a
comment */
use crate::domain::Thing;
"#,
    );
    assert!(!shape.partial);
    assert_eq!(shape.functions, 5);
    assert_eq!(shape.source_lines, 7);
    assert!(shape.crate_imports.contains("domain::Thing"));
}

#[test]
fn rust_shape_broken_input_is_partial() {
    assert!(measure("fn incomplete(").partial);
    assert_eq!(measure(&"const A:u8=0;\n".repeat(401)).source_lines, 401);
}
