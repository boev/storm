use std::{fs, io, os::unix::fs::PermissionsExt, path::Path};

use super::{fixture, fixture_command, native_binary, run_cli, TempHome};

fn write_pack(folder: &Path, manifest: &str) -> io::Result<()> {
    fs::create_dir_all(folder.join("helper"))?;
    fs::write(folder.join("pack.yml"), manifest)?;
    fs::write(
        folder.join("helper/SKILL.md"),
        "---\nname: helper\ndescription: A harmless pack fixture.\nlicense: MIT\n---\n\nRead fixture values.\n",
    )?;
    Ok(())
}

fn run(home: &TempHome, args: &[&str]) -> std::process::Output {
    run_cli(&native_binary(), home, args)
}

fn assert_success(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_failure(output: &std::process::Output) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn local_pack_add_activates_lists_and_removes_only_the_stored_copy() -> io::Result<()> {
    let (home, profile) = fixture(None)?;
    let source = home.path().join("source-pack");
    write_pack(
        &source,
        "name: fixture_pack\nversion: 1.0.0\nrequires: {tools: []}\nadds: {skills: [helper], rules: [], guardrails: []}\n",
    )?;
    let source_manifest = fs::read(source.join("pack.yml"))?;
    let source_skill = fs::read(source.join("helper/SKILL.md"))?;
    let source_arg = source.to_string_lossy().into_owned();
    let added = run(&home, &["pack", "add", &source_arg, "--yes"]);
    assert_success(&added);

    let installed = home.path().join("data/storm/packs/fixture_pack");
    assert_eq!(fs::read(installed.join("pack.yml"))?, source_manifest);
    assert_eq!(fs::read(installed.join("helper/SKILL.md"))?, source_skill);
    assert_eq!(fs::read(source.join("pack.yml"))?, source_manifest);
    assert_eq!(
        fs::metadata(installed.join("helper/SKILL.md"))?
            .permissions()
            .mode()
            & 0o111,
        0
    );
    let profile_text = fs::read_to_string(profile)?;
    assert!(profile_text.contains("fixture_pack"));
    let listed = run(&home, &["pack", "list"]);
    assert_success(&listed);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("fixture_pack\t1.0.0\tstored\tactive"));

    let removed = run(&home, &["pack", "remove", "fixture_pack"]);
    assert_success(&removed);
    assert!(!installed.exists());
    assert!(source.join("pack.yml").exists());
    let listed = run(&home, &["pack", "list"]);
    assert_success(&listed);
    assert!(!String::from_utf8_lossy(&listed.stdout).contains("fixture_pack"));
    Ok(())
}

#[test]
fn pack_add_refuses_hooks_tools_and_undeclared_content() -> io::Result<()> {
    let (home, _) = fixture(None)?;
    let cases = [
        (
            "tools_pack",
            "name: tools_pack\nversion: 1.0.0\nrequires: {tools: [python]}\nadds: {skills: [helper]}\n",
            false,
        ),
        (
            "hooks_pack",
            "name: hooks_pack\nversion: 1.0.0\nhooks: {before_start: run.py}\nadds: {skills: [helper]}\n",
            false,
        ),
        (
            "declared_tools",
            "name: declared_tools\nversion: 1.0.0\nadds: {skills: [helper], tools: [python]}\n",
            false,
        ),
        (
            "extra_file",
            "name: extra_file\nversion: 1.0.0\nadds: {skills: [helper]}\n",
            true,
        ),
    ];
    for (name, manifest, extra) in cases {
        let source = home.path().join(name);
        write_pack(&source, manifest)?;
        if extra {
            fs::write(source.join("extra.py"), "raise SystemExit(99)\n")?;
        }
        let source_arg = source.to_string_lossy().into_owned();
        let output = run(&home, &["pack", "add", &source_arg, "--yes"]);
        assert_failure(&output);
        assert!(!home.path().join("data/storm/packs").join(name).exists());
    }
    Ok(())
}

#[test]
fn legacy_pack_names_are_supported_but_active_unsafe_manifests_are_rejected() -> io::Result<()> {
    let (home, _) = fixture(Some("version: 1\npacks: [legacy_pack_name]\n"))?;
    let stored = home.path().join("data/storm/packs/legacy_pack_name");
    write_pack(
        &stored,
        "name: legacy_pack_name\nversion: 1.0.0\nrequires: {tools: []}\nadds: {skills: [helper]}\n",
    )?;
    let listed = run(&home, &["pack", "list"]);
    assert_success(&listed);
    assert!(
        String::from_utf8_lossy(&listed.stdout).contains("legacy_pack_name\t1.0.0\tstored\tactive")
    );

    fs::write(
        stored.join("pack.yml"),
        "name: legacy_pack_name\nversion: 1.0.0\nrequires: {tools: [python]}\nadds: {skills: [helper]}\n",
    )?;
    let rejected = run(&home, &["pack", "list"]);
    assert_failure(&rejected);
    Ok(())
}
#[test]
fn nested_skill_manifests_are_not_smuggled_inside_a_declared_skill() -> io::Result<()> {
    let (home, _) = fixture(None)?;
    let source = home.path().join("nested_skill_pack");
    write_pack(
        &source,
        "name: nested_skill_pack\nversion: 1.0.0\nadds: {skills: [helper]}\n",
    )?;
    let nested = source.join("helper/nested");
    fs::create_dir_all(&nested)?;
    fs::write(
        nested.join("SKILL.md"),
        "---\nname: nested\ndescription: Nested fixture.\nlicense: MIT\n---\n",
    )?;
    let source_arg = source.to_string_lossy().into_owned();
    let rejected = run(&home, &["pack", "add", &source_arg, "--yes"]);
    assert_failure(&rejected);
    assert!(!home
        .path()
        .join("data/storm/packs/nested_skill_pack")
        .exists());
    Ok(())
}

#[test]
fn executable_pack_files_are_rejected_before_storage() -> io::Result<()> {
    let (home, _) = fixture(None)?;
    let source = home.path().join("executable_pack");
    write_pack(
        &source,
        "name: executable_pack\nversion: 1.0.0\nadds: {skills: [helper]}\n",
    )?;
    let script = source.join("helper/install.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    let source_arg = source.to_string_lossy().into_owned();
    let rejected = run(&home, &["pack", "add", &source_arg, "--yes"]);
    assert_failure(&rejected);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("executable file"));
    assert!(!home
        .path()
        .join("data/storm/packs/executable_pack")
        .exists());
    Ok(())
}

#[test]
fn built_in_board_and_scoped_pack_instructions_launch_from_validated_snapshots() -> io::Result<()> {
    let (home, _) = fixture(Some(
        "version: 1\nupdate: {on_start: off}\npacks: [board, instruction_pack]\n",
    ))?;
    let stored = home.path().join("data/storm/packs/instruction_pack");
    fs::create_dir_all(stored.join("rules"))?;
    fs::create_dir_all(stored.join("guardrails"))?;
    fs::create_dir_all(stored.join("reference"))?;
    fs::write(stored.join("reference/SKILL.md"), "---\nname: read-reference\ndescription: Read the example reference.\nlicense: MIT\n---\n\nRead the reference.\n")?;
    fs::write(
        stored.join("pack.yml"),
        "name: instruction_pack\nversion: 1.0.0\nrequires: {tools: []}\nadds: {skills: [reference], rules: [rules/launch.md], guardrails: [guardrails/guard.md]}\n",
    )?;
    fs::write(stored.join("rules/launch.md"), "Scoped rule fixture.")?;
    fs::write(
        stored.join("guardrails/guard.md"),
        "Scoped guardrail fixture.",
    )?;
    let listed = run(&home, &["pack", "list"]);
    assert_success(&listed);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("board\t1.2.0\tbuiltin\tactive"));
    assert!(!home.path().join("data/storm/packs/board").exists());
    let omp = home.path().join("data/storm/tools/omp/19.4.8/omp");
    super::fixture_tool(
        &omp,
        r#"#!/bin/sh
case "$1" in
 config) printf '{"value":null}\n';;
 models) printf '{"models":[]}\n';;
 session) printf '{"held":[],"unknown":[]}\n';;
 --cwd)
  profile= prompt=
  while [ "$#" -gt 0 ]; do
   case "$1" in
    --config) [ -n "$profile" ] || profile=$2; shift;;
    --append-system-prompt) prompt=$2; shift;;
   esac
   shift
  done
  grep -Fq 'packs/instruction_pack/reference' "$profile" || exit 7
  grep -Fq 'packs/board' "$profile" || exit 11
  grep -Fq 'Scoped rule fixture' "$prompt" || exit 8
  grep -Fq 'Scoped guardrail fixture' "$prompt" || exit 9
  printf 'launched\n'
  ;;
*) exit 10;;
esac
"#,
    )?;
    let launch = || {
        fixture_command(native_binary(), &home)
            .args(["ai", "--new"])
            .output()
    };
    let launched = launch()?;
    assert_success(&launched);
    assert!(String::from_utf8_lossy(&launched.stdout).contains("launched"));
    let board = home.path().join("data/storm/packs/board");
    assert!(!board.exists());
    fs::create_dir(&board)?;
    let contract = board.join("contract.yml");
    fs::write(&contract, "# Owner-selected board contract\n")?;
    assert_success(&launch()?);
    let legacy = board.join("pack.yml");
    fs::write(&legacy, "name: board\nadds: {hooks: [legacy-hook]}\n")?;
    assert_success(&launch()?);
    assert_success(&run(&home, &["pack", "remove", "board"]));
    assert_eq!(
        fs::read_to_string(contract)?,
        "# Owner-selected board contract\n"
    );
    assert_eq!(
        fs::read_to_string(legacy)?,
        "name: board\nadds: {hooks: [legacy-hook]}\n"
    );
    let source = home.path().join("reserved");
    write_pack(
        &source,
        "name: board\nversion: 1.0.0\nadds: {skills: [helper]}\n",
    )?;
    let rejected = run(
        &home,
        &[
            "pack",
            "add",
            source.to_str().expect("fixture path"),
            "--yes",
        ],
    );
    assert_failure(&rejected);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("reserved"));
    Ok(())
}
