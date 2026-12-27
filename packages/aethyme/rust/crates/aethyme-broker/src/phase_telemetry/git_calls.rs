//! Fixed operation labels only. Never copy a path or ref from argv.
use std::cell::Cell;
thread_local! { static CALLER: Cell<&'static str> = const { Cell::new("other") }; }

pub(crate) struct Caller(&'static str);
impl Drop for Caller {
    fn drop(&mut self) {
        CALLER.set(self.0);
    }
}

pub(crate) fn git_caller(label: &'static str) -> Caller {
    Caller(CALLER.replace(label))
}

pub(super) fn key(words: &[&str], name: &'static str) -> String {
    let shape = match name {
        "rev_parse" if words.contains(&"--show-toplevel") => "root",
        "rev_parse" if words.contains(&"--git-common-dir") => "common_dir",
        "rev_parse" if words.contains(&"--abbrev-ref") => "branch_name",
        "rev_parse" if words.contains(&"--verify") => "verify",
        "rev_parse" if words.contains(&"--git-path") => "git_path",
        "merge_base" if words.contains(&"--is-ancestor") => "ancestor",
        _ => name,
    };
    format!("{}.{}", CALLER.get(), shape)
}

#[test]
fn scoped_labels_do_not_expose_arguments() {
    let args = ["rev-parse", "--verify", "private-branch"];
    {
        let _scope = git_caller("push_overlap");
        assert_eq!(key(&args, "rev_parse"), "push_overlap.verify");
    }
    assert_eq!(key(&args, "rev_parse"), "other.verify");
}
