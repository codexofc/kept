//! Cleaning a model command's output.
use kept::questions::{parse_output, MAX_QUESTIONS};

#[test]
fn model_output_is_cleaned_into_at_most_three_questions() {
    let raw = "\u{1b}[0m\n> build · some-model\n\u{1b}[0m\n1. Which database does the worktree use?\n- How does it connect to the database?\n\"Which port does the database listen on?\"\nA fourth question too many?\nshort\n";
    let q = parse_output(raw);
    assert_eq!(q.len(), MAX_QUESTIONS, "{q:?}");
    assert_eq!(q[0], "Which database does the worktree use?");
    assert_eq!(q[1], "How does it connect to the database?");
    assert_eq!(q[2], "Which port does the database listen on?");
}
