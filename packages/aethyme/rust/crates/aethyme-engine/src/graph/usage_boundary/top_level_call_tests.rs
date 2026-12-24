use super::contains_top_level_call;

#[test]
fn calls_are_found_wherever_an_expression_may_start() {
    for line in [
        "helper();",
        "$x = helper();",
        "$x = helper ( 1 );",
        "if (!helper()) {",
        "\\helper();",
        "return helper();",
        "RETURN\thelper();",
        "echo helper(), PHP_EOL;",
        "$a and helper();",
        "} else helper();",
        "throw helper();",
        "yield helper();",
        "yield from helper();",
        "case helper():",
        "my_helper(helper());",
    ] {
        assert!(contains_top_level_call(line, "helper"), "{line}");
    }
}

#[test]
fn declarations_other_names_and_prose_are_not_calls() {
    for line in [
        "function helper() {",
        "new helper();",
        "return new helper();",
        "my_helper();",
        "helper_two();",
        "$helper();",
        "return $helper();",
        "$this->helper();",
        "return $this -> helper();",
        "return Tools::helper();",
        "return helper;",
        "* Calls helper() first.",
        "* The value from helper() is cached.",
    ] {
        assert!(!contains_top_level_call(line, "helper"), "{line}");
    }
}
