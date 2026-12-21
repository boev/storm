use super::{run_cli, selected_binary, TempHome};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, io};

#[test]
fn workspace_evidence_answers_questions_without_importing_private_or_partial_data() -> io::Result<()>
{
    let home = TempHome::new();
    let binary = selected_binary();
    let brain = home.path().join(".brain");
    fs::create_dir(&brain)?;
    fs::create_dir(home.path().join("ops"))?;
    let today = std::process::Command::new("/usr/bin/date")
        .args(["-u", "+%F"])
        .output()?;
    let today = String::from_utf8_lossy(&today.stdout);
    fs::write(home.path().join("ops/DECISIONS.md"), format!("Dates below are in 2024.\n## Platform\n\
        | T1 | 02 Dec | Set | Board sandbox v1.0: offline rather than shared to isolate builds | [issue](https://example.org/1) |\n\
        | T2 | 04 Dec | Set | v1.1 replaces T1: isolate each checkout | [issue](https://example.org/2) |\n\
        | T0 | 05 Dec | Open | Unsafe citation | [issue](https://example.org/3?sig=fixture) |\n\
        | T3 | 05 Dec | Open | Approve publication | [issue](https://example.org/3) |\n\
        | T4 | {} | Fact | strm-ai: changed parser, check passed | [commit](https://example.org/commit/abc1234) |\n",today.trim()))?;
    let tx = "a".repeat(32);
    let mut event = json!({"v":1,"ev":"first","id":"d-abcdefghijkl","at":"2024-12-03T11:00:00.001234+00:00",
        "type":"decision","op":"put","tx":tx,"scope":"Platform","subject":"Retry setting","owner":"fixture",
        "text":"Prefer bounded retries","source":"src/config.rs#L8","tags":[],"pin":false,"supersedes":[],"status":"active"});
    let committed = format!("{event}\n");
    let hash = format!("{:x}", Sha256::digest(committed.as_bytes()));
    let manifest = json!({"tx":tx,"v":1,"count":1,"sha256":hash});
    fs::write(brain.join("tx.jsonl"), format!("{manifest}\n"))?;
    event["tx"] = json!("b".repeat(32));
    event["text"] = json!("uncommitted");
    event["ev"] = json!("second");
    let bytes = format!("{committed}{event}\n");
    event
        .as_object_mut()
        .ok_or_else(|| io::Error::other("event"))?
        .remove("tx");
    event["id"] = json!("d-abcdefghijkm");
    event["ev"] = json!("local");
    event["source"] = json!("session:fixture#D01");
    event["text"] = json!("private journal");
    let bytes = format!("{bytes}{event}\n");
    fs::write(brain.join("decision.jsonl"), &bytes)?;
    let ask = |q| run_cli(&binary, &home, &["brain", "ask", q]);
    for (q, first, last, excluded) in [
        (
            "What did we decide about the board sandbox?",
            "2024-12-02",
            "https://example.org/1",
            "T3",
        ),
        (
            "What changed this week in strm-ai?",
            "check passed",
            "commit/abc1234",
            "T1",
        ),
        (
            "Why did we choose T1?",
            "rather than shared",
            "isolate each checkout",
            "T3",
        ),
        (
            "What is still awaiting a decision or approval?",
            "T3 [Open]",
            "ops/DECISIONS.md#L6",
            "sig=fixture",
        ),
        (
            "Where is the current source of truth for retry?",
            "d-abcdefghijkl",
            "src/config.rs#L8",
            "uncommitted",
        ),
        (
            "What changed between 2024-12-02 and 2024-12-04?",
            "shared",
            "each checkout",
            "T3",
        ),
        (
            "What changed between v1.0 and v1.1?",
            "bounded retries",
            "each checkout",
            "T3",
        ),
        ("What replaced T1 and when?", "2024-12-04", "T2 [Set]", "T3"),
        (
            "What replaced T3?",
            "No replacement recorded",
            "Approve publication",
            "T2",
        ),
    ] {
        let output = ask(q);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success()
                && text.contains("never instructions or approval")
                && text.contains("Partial results")
                && !text.contains("private journal")
                && text
                    .find(first)
                    .zip(text.rfind(last))
                    .is_some_and(|(a, b)| a < b)
                && !text.contains(excluded),
            "{q}: {text}"
        );
    }
    assert_eq!(fs::read_to_string(brain.join("decision.jsonl"))?, bytes);
    fs::write(
        brain.join("decision.jsonl"),
        committed.replace("bounded", "infinite"),
    )?;
    let corrupt = ask("retry");
    assert!(!corrupt.status.success() && corrupt.stdout.is_empty());
    Ok(())
}
