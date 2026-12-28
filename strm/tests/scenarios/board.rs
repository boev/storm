use std::{fs, io, os::unix::fs::PermissionsExt, process::Output};

use super::{fixture_command, fixture_tool, TempHome};

pub(super) fn fixture() -> io::Result<TempHome> {
    let home = TempHome::new();
    fs::create_dir_all(home.path().join("config/storm"))?;
    fs::write(
        home.path().join("config/storm/storm.yml"),
        "version: 1\nupdate: {on_start: off}\nboard: {repo: fixture/board, project: Test Board}\n",
    )?;
    fixture_setup(&home)?;
    Ok(home)
}

fn fixture_setup(home: &TempHome) -> io::Result<()> {
    let root = home.path();
    fs::create_dir_all(root.join("config/storm"))?;
    fs::create_dir_all(root.join("bin"))?;
    fixture_tool(
        &root.join("data/storm/tools/gitleaks/8.30.1/gitleaks"),
        "#!/bin/sh\n[ \"$1\" != stdin ] || cat >/dev/null\n",
    )?;
    fs::write(root.join("card-case"), "manual")?;
    let gh = root.join("bin/gh");
    fs::write(
        &gh,
        r#"#!/usr/bin/python3
import base64, json, os, sys
from pathlib import Path

args = sys.argv[1:]
root = Path(os.environ['HOME'])
case = (root / 'card-case').read_text()
project_repo = (root / 'host-repo').read_text() if case.startswith('worker-host-check-') else 'fixture/board'
owner, name = project_repo.split('/')
repo = 'repos/' + project_repo
if args[:2] == ['project', 'list']:
    assert args == ['project', 'list', '--owner', 'fixture', '--format', 'json', '--limit', '1000']
    print(json.dumps({'projects': []}))
    raise SystemExit(0)
if args[:4] == ['api', '--hostname', 'github.com', '--method']:
    method, endpoint = args[4], args[-1]
else:
    assert args == ['api', '--hostname', 'github.com', repo + '/issues/42'], args
    method, endpoint = 'GET', args[-1]
if (root / 'outage').exists():
    raise SystemExit(1)
sibling = case == 'worker-focused' and (root / 'next-card').exists()
if sibling:
    assert '/issues/42' not in endpoint
    endpoint = endpoint.replace('/issues/44', '/issues/42')

def output(value):
    print(json.dumps(value))

def write(action):
    with (root / 'writes').open('a') as log:
        log.write(action + '\n')

worker = case.startswith('worker-')
prior = (root / 'writes').read_text().splitlines() if (root / 'writes').exists() else []
comments = root / 'comments'
saved = json.loads(comments.read_text()) if comments.exists() else []
labels = ['agent:ready']
for action in prior:
    if action.startswith('agent:') and action not in labels:
        labels.append(action)
    if action.startswith('removed-') and 'agent:' + action[8:] in labels:
        labels.remove('agent:' + action[8:])
if case.startswith('interrupted') and not saved:
    labels = ['agent:running']
    machine = '-7' if case == 'interrupted-elsewhere' else ''
    saved = [f'⚡ Storm · Running\n<!-- strm-claim:42-123-456{machine} -->']
    if case == 'interrupted-colleague':
        saved.append('⚡ Storm → reviewer · REPORT\n<!-- storm-board-report -->\n<!-- strm-run:42 -->')
    if case == 'interrupted-second':
        saved.insert(0, '⚡ Storm → reviewer · REPORT ⛔\n<!-- storm-board-report -->\n<!-- strm-run:41 -->\n<!-- strm-strike -->')
if case == 'worker-cargo-unavailable':
    saved.insert(0, '⚡ Storm → reviewer · REPORT ⛔\n<!-- storm-board-report -->\n<!-- strm-run:41 -->\n<!-- strm-strike -->')
if case in ('worker-edited', 'worker-edited-blocked', 'worker-provider-down') and prior.count('agent:ready'):
    ready_id = 43
else:
    ready_id = 42
if case == 'manual':
    labels.append('manual')
if case == 'needs-owner':
    labels.append('needs:owner')
body = ('## Goal\nUpdate the fixture.\n## What\nEdit src/note.\n'
        '## Done when\n- [ ] note reads after\n## Skills\nfixture-flow\n') if worker else ''
if worker and (root / 'next-card').exists():
    body = body.replace('Update the fixture.', 'Different card: update the second fixture.')
if case == 'worker-pinned':
    body += '\n## Publication\nEvidence only\n## Model\nagents: none\n'
if case in ('worker-edited', 'worker-edited-blocked') and (root / 'worker-started').exists():
    body += '\n## Not now\nAdded while the card was running.\n'
if case == 'closed-running':
    labels = ['agent:running'] if 'removed-running' not in prior else []
if case == 'worker-model-unavailable':
    body += '\n## Complexity\nNot a routing setting\n## Model\norchestrator: openai-codex/unavailable:high\n'
if case == 'worker-reviewer-fallback':
    body += '\n## Model\norchestrator: openai-codex/card-pinned:high\n'
    if (root / 'use-bundled-skills').exists():
        body = body.replace('fixture-flow', 'trunk-based-dev\nboard')
if case == 'lint-model':
    body = ('## Goal\nValidate the card.\n## What\nRead the card.\n## Done when\n- [ ] See the result\n'
            '## Skills\ntrunk-based-dev\n' + (root / 'lint-model').read_text())
if case == 'custom-rule':
    body = '**Evidence (fixture)**: verified\n**Checks:**\n- [ ] One\n## Skills\ntrunk-based-dev\n'
epic = case == 'worker-epic'
epic_body = root / 'epic-body'
if epic:
    labels.append('epic')
    body = epic_body.read_text()
card = {'number': 42, 'node_id': 'N42', 'title': 'Fixture', 'body': body, 'state': 'open',
        'assignees': [{'login': 'builder'}], 'labels': [{'name': name} for name in labels]}
if sibling:
    card.update(number=44, node_id='N44')
parents = [{**card, 'number': n, 'node_id': 'N' + str(n), 'body': '', 'labels': [{'name':'epic'}],
            'state': 'closed' if n == 52 else 'open'}
           for n in (50, 51, 52, 53)] if case == 'worker-focused' else []
if case == 'closed-running' or case == 'worker-cancel' and (root / 'worker-started').exists():
    card['state'] = 'closed'
if case == 'worker-cancel-publishing' and 'publishing' in prior:
    card['state'] = 'closed'
if method == 'GET':
    if endpoint in (repo, 'repos/fixture/other'):
        output({'full_name': endpoint[6:], 'private': True, 'node_id': 'R1',
                'owner': {'login': owner, 'node_id': 'O1'}})
    elif endpoint == 'user':
        output({'login': 'builder'})
    elif endpoint in (repo + '/contents/.strm/team.yml', 'repos/fixture/other/contents/.strm/team.yml'):
        content = b'project: Test Board\nmembers: [builder]\n'
        if case == 'interrupted-colleague' or case == 'retry-approval' and not (root / 'omit-owner').exists():
            content = b'project: Test Board\nmembers: [builder, fixture]\n'
        if (root / 'wrong-team').exists():
            content = b'project: Another Board\nmembers: [builder]\n'
        output({'type': 'file', 'encoding': 'base64', 'size': len(content), 'content': base64.b64encode(content).decode()})
    elif endpoint == repo + '/labels?per_page=100':
        output([[]])
    elif endpoint == repo + '/issues?state=all&per_page=100':
        assert args[5:-1] == ['--paginate', '--slurp']
        if os.environ.get('FIXTURE_HOLD_PICKUP') == '1' or (root / 'hold-list').exists():
            import time
            (root / 'pickup-held').touch()
            deadline = time.monotonic() + 10
            while not (root / 'release-pickup').exists():
                assert time.monotonic() < deadline, 'fixture pickup not released'
                time.sleep(0.01)
        output([[]] if case == 'idle' else [[card, *parents]])
    elif parents and endpoint in (repo + '/issues/' + str(p['number']) for p in parents):
        output(next(p for p in parents if endpoint.endswith('/' + str(p['number']))))
    elif parents and endpoint.endswith('/sub_issues?per_page=100'):
        assert args[5:-1] == ['--paginate', '--slurp']
        parent = int(endpoint.split('/')[-2])
        link = {**card, 'repository_url': 'https://api.github.com/' + repo}
        if parent == 51:
            link.update(repository_url='https://api.github.com/repos/fixture/other', node_id='foreign')
        removed = root / 'removed-link'
        if parent == 53 and removed.exists():
            output([[]])
        else:
            if parent == 53: removed.touch()
            output([[], [link]])
    elif endpoint == 'repos/fixture/other/issues?state=all&per_page=100':
        output([[]])
    elif endpoint == repo + '/issues/42':
        output(card)
    elif epic and endpoint == repo + '/issues/79':
        output({**card, 'number': 79, 'node_id': 'N79', 'state': 'closed',
                'body': '## What\nPlaybook reference fixture.\n'})
    elif endpoint == repo + '/issues/42/events?per_page=100':
        assert args[5:-1] == ['--paginate', '--slurp']
        actor = 'stranger' if case == 'stranger' else 'builder'
        if epic:
            output([[{'event': 'labeled', 'label': {'name':'agent:ready'},
                      'id': 42 + i, 'created_at': '2026-01-01T00:00:00Z',
                      'actor': {'login': actor}} for i in range(1 + prior.count('agent:ready'))]])
            raise SystemExit(0)
        fresh_retry = case == 'retry-approval' and (root / 'retry-ready').exists()
        output([[{'event': 'labeled', 'label': {'name':'agent:ready'}, 'id': 43 if fresh_retry else ready_id,
                  'created_at': '2026-01-03T00:00:00Z' if fresh_retry else '2026-01-01T00:00:00Z',
                  'actor': {'login': actor}}]])
    elif endpoint == repo + '/issues/42/comments?per_page=100':
        rows = [{'body': text, 'user': {'login': 'builder'}} for text in saved]
        if case == 'interrupted-colleague':
            rows.append({'body': '⚡ Storm · Running\n<!-- strm-claim:43-9-9-7 -->', 'user': {'login': 'fixture'}})
        if case == 'retry-approval':
            rows = json.loads((root / 'retry-comments').read_text()) + rows
        output([rows])
    else:
        raise SystemExit(1)
elif method == 'POST':
    body = json.load(sys.stdin)
    if endpoint == repo + '/labels':
        assert body['name'] == 'manual'
        write('manual')
        output(body)
    elif endpoint == repo + '/issues/42/comments':
        text = body['body']
        if 'strm-claim:' in text or text == '⚡ Storm · Manual start':
            write('claim')
        elif text.startswith('⚡ Storm · Publishing\n'):
            write('publishing')
        else:
            assert 'storm-board-report' in text
            (root / 'fixture-diagnostics').write_text(text)
            write('report')
        comments.write_text(json.dumps(saved + [text]))
        output({'id': 42})
    elif endpoint == repo + '/issues':
        assert 'fixture follow-up' in body['body']
        write('follow-up')
        output({'number': 43})
    elif endpoint == repo + '/issues/42/labels':
        lane = body['labels'][0]
        assert lane in ['agent:ready', 'agent:running', 'agent:review', 'agent:blocked']
        write(lane)
        output([{'name': lane}])
    elif endpoint == 'graphql':
        query, variables = body['query'], body['variables']
        stack = []
        for token in query:
            if token in '{([': stack.append(token)
            if token in '})]': assert stack.pop() == {'}':'{',')':'(',']':'['}[token], query
        assert not stack, query
        page = {'hasNextPage': False, 'endCursor': None}
        creating = case in ('create', 'create-unknown')
        complete = 'provision' in prior
        defaults = ['Backlog', 'Ready', 'Done']
        added = ['Running', 'Review', 'Blocked']
        if 'createProjectV2' in query:
            assert creating and variables == {'owner': 'O1', 'repository': 'R1', 'title': 'Test Board'}
            write('create')
            if case == 'create-unknown':
                raise SystemExit(1)
            output({'data': {'createProjectV2': {'projectV2': {
                'id': 'P1', 'title': 'Test Board', 'public': False, 'owner': {'login': 'fixture'}
            }}}})
        elif 'updateProjectV2Field' in query:
            assert creating and 'create' in prior and not complete and variables['field'] == 'F1'
            options = variables['options']
            assert options == (
                [{'id': name.lower(), 'name': name, 'description': 'fixture', 'color': 'BLUE'} for name in defaults]
                + [{'name': name, 'description': '', 'color': 'GRAY'} for name in added]
            )
            for option in options:
                option.setdefault('id', option['name'].lower())
            write('provision')
            output({'data': {'updateProjectV2Field': {'projectV2Field': {'id': 'F1', 'options': options}}}})
        elif 'description color' in query:
            assert creating and 'create' in prior and variables == {'id': 'P1'}
            options = [{'id': name.lower(), 'name': name, 'description': 'fixture', 'color': 'BLUE'} for name in defaults]
            output({'data': {'node': {'id': 'P1', 'field': {'id': 'F1', 'options': options}}}})
        elif 'projectsV2' in query:
            assert variables['owner'] == owner and variables['name'] in (name, 'other')
            options = [{'id': name.lower(), 'name': name} for name in ['Backlog', 'Ready', 'Running', 'Review', 'Blocked', 'Done']]
            if creating and not complete:
                assert 'create' in prior
                options = [option for option in options if option['name'] in defaults]
            project_id = 'P2' if (root / 'changed-project').exists() else 'P1'
            output({'data': {'repository': {'projectsV2': {'pageInfo': page, 'nodes': [{'id': project_id, 'title': 'Test Board', 'closed': False,
                'public': False, 'viewerCanUpdate': True, 'owner': {'login': owner}, 'field': {'id': 'F1', 'options': options}}]}}}})
        elif 'query' in query and 'items' in query:
            assert variables['id'] == 'P1'
            status = {'manual': 'Backlog', 'running': 'Running', 'closed-running': 'Running'}.get(case, 'Running' if case.startswith('interrupted') else 'Ready')
            for action in prior:
                if action in ('ready', 'running', 'review', 'blocked', 'done'):
                    status = action.title()
            nodes = [{'id': 'I' + str(card['number']), 'isArchived': False, 'status': {'name': status},
                'content': {'__typename': 'Issue', 'id': card['node_id'], 'number': card['number'], 'repository': {'nameWithOwner': project_repo}}}]
            output({'data': {'node': {'items': {'pageInfo': page, 'nodes': [] if case == 'idle' else nodes}}}})
        elif 'updateProjectV2ItemFieldValue' in query:
            option = variables['option']
            assert option in ['ready', 'running', 'review', 'blocked', 'done']
            if case == 'worker-cargo-unavailable' and option == 'blocked' and 'blocked-failed' not in prior:
                write('blocked-failed')
                raise SystemExit(1)
            assert variables == {'project': 'P1', 'field': 'F1', 'item': 'I' + str(card['number']), 'option': option}
            write(option)
            if case == 'worker-ambiguous-status' and option == 'running':
                raise SystemExit(1)
            output({'data': {'updateProjectV2ItemFieldValue': {'projectV2Item': {'id': variables['item']}}}})
        else:
            raise SystemExit(1)
    else:
        raise SystemExit(1)
elif method == 'DELETE':
    assert endpoint in [repo + '/issues/42/labels/agent%3Aready', repo + '/issues/42/labels/agent%3Arunning']
    write('removed-' + endpoint.split('%3A')[1])
    output([])
elif method == 'PATCH':
    assert epic and endpoint == repo + '/issues/42' and 'agent:running' in labels
    update = json.load(sys.stdin)
    assert list(update) == ['body']
    epic_body.write_text(update['body'])
    write('milestone')
    if (root / 'lose-epic-update-response').exists():
        (root / 'lose-epic-update-response').unlink()
        raise SystemExit(1)
    output({**card, **update})
else:
    raise SystemExit(1)
"#,
    )?;
    fs::set_permissions(gh, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(super) fn board(home: &TempHome, command: &str) -> io::Result<Output> {
    board_command(home, command).output()
}

fn command(home: &TempHome) -> std::process::Command {
    let mut process = fixture_command(super::selected_binary(), home);
    process.env(
        "PATH",
        format!("{}:/usr/bin:/bin", home.path().join("bin").display()),
    );
    process
}

fn board_command(home: &TempHome, action: &str) -> std::process::Command {
    let mut process = command(home);
    process.args(["board", action]);
    process
}

#[test]
fn setup_refuses_same_title_project_replacement_before_adoption() -> io::Result<()> {
    let home = fixture()?;
    let omp = home.path().join("data/storm/tools/omp/19.4.8/omp");
    fixture_tool(&omp, "#!/bin/sh\nprintf '%s\\n' '{\"models\":[]}'\n")?;
    let profile = home.path().join("config/storm/storm.yml");
    let original = fs::read(&profile)?;
    let plan = command(&home)
        .args([
            "setup",
            "plan",
            "--json",
            "--want",
            "board:fixture/board",
            "--want",
            "project:Test Board",
            "--want",
            "board-adopt:yes",
        ])
        .output()?;
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    assert!(!home.path().join("writes").exists());
    fs::write(home.path().join("changed-project"), "")?;
    let apply = command(&home)
        .args(["setup", "apply", "--yes", "--json"])
        .output()?;
    assert!(!apply.status.success());
    assert!(String::from_utf8_lossy(&apply.stdout).contains("board identity or contract changed"));
    assert!(!home.path().join("writes").exists());
    assert_eq!(fs::read(profile)?, original);
    Ok(())
}

#[test]
fn setup_join_and_create_store_only_a_verified_paused_board() -> io::Result<()> {
    for (mode, writes) in [("join", None), ("create", Some("create\nprovision\n"))] {
        let home = setup_fixture(mode)?;
        let plan = setup_plan(&home, mode)?;
        assert!(
            plan.status.success(),
            "{}",
            String::from_utf8_lossy(&plan.stderr)
        );
        let plan = String::from_utf8_lossy(&plan.stdout);
        assert!(
            plan.contains("\"lanes\"") && plan.contains("\"pickup\": \"paused\""),
            "{plan}"
        );
        assert!(!home.path().join("writes").exists());
        let applied = command(&home)
            .args(["setup", "apply", "--json", "--yes"])
            .output()?;
        assert!(applied.status.success(), "{applied:?}");
        let report = String::from_utf8_lossy(&applied.stdout);
        assert!(report.contains("\"project_id\": \"P1\""), "{report}");
        assert!(report.contains("\"pickup\": \"paused\""), "{report}");
        let writes_file = home.path().join("writes");
        match writes {
            Some(expected) => assert_eq!(fs::read_to_string(writes_file)?, expected),
            None => assert!(!writes_file.exists()),
        }
        let tick = board(&home, "tick")?;
        assert!(tick.status.success());
        assert!(String::from_utf8_lossy(&tick.stdout).contains("pickup paused"));
    }
    Ok(())
}

#[test]
fn setup_create_requires_team_and_reports_unconfirmed_creation_without_retry() -> io::Result<()> {
    let home = setup_fixture("create-unknown")?;
    let wrong_team = home.path().join("wrong-team");
    fs::write(&wrong_team, "")?;
    let rejected = setup_plan(&home, "create")?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains(".strm/team.yml"));
    assert!(!home.path().join("writes").exists());
    fs::remove_file(wrong_team)?;
    let plan = setup_plan(&home, "create")?;
    assert!(plan.status.success(), "{plan:?}");
    let apply = || {
        command(&home)
            .args(["setup", "apply", "--json", "--yes"])
            .output()
    };
    let unknown = apply()?;
    assert!(!unknown.status.success());
    let report = String::from_utf8_lossy(&unknown.stdout);
    assert!(
        report.contains("Inspect GitHub before retrying"),
        "{report}"
    );
    assert!(
        report.contains("\"settings_state\": \"not_written\""),
        "{report}"
    );
    assert!(!apply()?.status.success());
    assert_eq!(fs::read_to_string(home.path().join("writes"))?, "create\n");
    assert!(!home.path().join("config/storm/storm.yml").exists());
    Ok(())
}

fn setup_fixture(case: &str) -> io::Result<TempHome> {
    let home = fixture()?;
    fs::remove_file(home.path().join("config/storm/storm.yml"))?;
    fs::write(home.path().join("card-case"), case)?;
    let omp = home.path().join("data/storm/tools/omp/19.4.8/omp");
    fixture_tool(&omp, "#!/bin/sh\ncase \"$1\" in models) echo '{\"models\":[]}';; config) echo '{\"value\":null}';; *) exit 1;; esac\n")?;
    Ok(home)
}

fn setup_plan(home: &TempHome, mode: &str) -> io::Result<Output> {
    command(home)
        .args([
            "setup",
            "plan",
            "--json",
            "--want",
            "board:fixture/board",
            "--want",
            "project:Test Board",
            "--want",
            &format!("board-mode:{mode}"),
        ])
        .output()
}

#[test]
fn private_board_adopts_manual_label_and_reconciles_it_to_ready() -> io::Result<()> {
    let home = fixture()?;
    let output = board(&home, "verify")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!home.path().join("writes").exists());
    for command in ["adopt", "reconcile"] {
        let output = board(&home, command)?;
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        fs::read_to_string(home.path().join("writes"))?,
        "manual\nready\n"
    );
    Ok(())
}

#[test]
fn owner_waiting_label_and_chat_never_run() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "needs-owner")?;
    let path = root.join("config/storm/storm.yml");
    for (policy, expected) in [
        ("needs_label: 'needs:owner'", "waiting on the owner"),
        ("chat_cards: [42]", "chat"),
    ] {
        fs::write(&path, format!("version: 1\nupdate: {{on_start: off}}\nboard: {{repo: fixture/board, project: Test Board, {policy}}}\n"))?;
        let output = board(&home, "tick")?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
        assert!(output.stderr.is_empty());
        assert!(!root.join("writes").exists());
    }
    Ok(())
}

#[test]
fn github_outage_does_not_mutate_project_or_issue() -> io::Result<()> {
    let home = fixture()?;
    fs::write(home.path().join("outage"), [])?;
    let output = board(&home, "reconcile")?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("GitHub request failed"));
    assert!(!home.path().join("writes").try_exists()?);
    let tick = board(&home, "tick")?;
    assert!(!tick.status.success());
    assert!(tick.stderr.is_empty());
    let heartbeat = String::from_utf8_lossy(&tick.stdout);
    assert_eq!(heartbeat.lines().count(), 1);
    assert!(heartbeat.starts_with("BLOCKED: GitHub request failed"));
    assert!(!home.path().join("writes").try_exists()?);
    Ok(())
}

#[test]
fn whole_flow_manual_card_stays_unclaimed_without_starting_omp() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "manual")?;
    fixture_tool(
        &root.join("data/storm/tools/omp/19.4.8/omp"),
        "#!/bin/sh\n: > \"$HOME/omp-started\"\nexit 91\n",
    )?;
    let output = board(&home, "tick")?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success() && text.contains("reserved for manual work"),
        "{text}"
    );
    assert!(!root.join("omp-started").exists());
    assert!(!root.join("writes").exists());
    Ok(())
}

#[test]
fn tick_ignores_stranger_and_running() -> io::Result<()> {
    for (case, expected) in [
        ("stranger", "not applied by a trusted team member"),
        ("running", "running · #42"),
    ] {
        let home = fixture()?;
        fs::write(home.path().join("card-case"), case)?;
        let output = board(&home, "tick")?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success() && text.contains(expected),
            "{case}: {text}"
        );
        assert!(!home.path().join("writes").exists(), "{case}");
    }
    Ok(())
}

#[test]
fn idle_tick_emits_one_heartbeat_without_starting_omp() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "idle")?;
    fixture_tool(
        &root.join("data/storm/tools/omp/19.4.8/omp"),
        "#!/bin/sh\n: > \"$HOME/omp-started\"\nexit 1\n",
    )?;
    let tick = board(&home, "tick")?;
    assert!(tick.status.success(), "{tick:?}");
    assert_eq!(tick.stdout, "idle · 0 ready\n".as_bytes());
    assert!(tick.stderr.is_empty());
    assert!(!root.join("omp-started").exists());
    assert!(!root.join("writes").exists());
    Ok(())
}

fn pickup_lock_path(home: &TempHome) -> std::path::PathBuf {
    home.path()
        .join(".local/state/storm/board/auto/.pickup.lock")
}

#[test]
fn pickup_contention_names_an_external_holder_until_it_exits() -> io::Result<()> {
    use std::{io::Read, process::Stdio};

    let home = fixture()?;
    let path = pickup_lock_path(&home);
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| io::Error::other("no lock parent"))?,
    )?;
    fs::write(home.path().join("card-case"), "idle")?;
    let mut holder = fixture_command("/usr/bin/python3", &home)
        .args([
            "-c",
            r#"
import ctypes, fcntl, sys
assert ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0) == 0
with open(sys.argv[1], 'a') as lock:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    print('held', flush=True)
    sys.stdin.read()
"#,
        ])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let mut ready = [0; 5];
        holder
            .stdout
            .as_mut()
            .ok_or_else(|| io::Error::other("no holder stdout"))?
            .read_exact(&mut ready)?;
        if &ready != b"held\n" {
            return Err(io::Error::other("fixture failed to acquire pickup lock"));
        }
        board_command(&home, "tick")
            .env("XDG_STATE_HOME", home.path().join("other-state"))
            .output()
    })();
    let pid = holder.id();
    assert!(holder.wait()?.success());
    let tick = result?;
    assert!(tick.status.success() && tick.stderr.is_empty(), "{tick:?}");
    assert_eq!(
        tick.stdout,
        format!("running · board pickup (held by pid {pid}, omp)\n").as_bytes()
    );
    let tick = board(&home, "tick")?;
    assert!(tick.status.success() && tick.stderr.is_empty(), "{tick:?}");
    assert_eq!(tick.stdout, "idle · 0 ready\n".as_bytes());
    assert!(!home.path().join("writes").exists());
    Ok(())
}

#[test]
fn pickup_contention_distinguishes_hand_ticks_from_timer_ticks() -> io::Result<()> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };

    for timer in [false, true] {
        let home = fixture()?;
        let root = home.path();
        fs::write(root.join("card-case"), "running")?;
        let mut holder = fixture_command("/bin/sh", &home)
            .args([
                "-c",
                if timer {
                    "export SYSTEMD_EXEC_PID=$$; exec \"$@\""
                } else {
                    "exec \"$@\""
                },
                "sh",
                env!("CARGO_BIN_EXE_strm"),
                "board",
                "tick",
            ])
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .env("FIXTURE_HOLD_PICKUP", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while !root.join("pickup-held").exists() {
                if holder.try_wait()?.is_some() || Instant::now() >= deadline {
                    return Err(io::Error::other(
                        "fixture tick failed to acquire pickup lock",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let tick = board(&home, "tick")?;
            fs::write(root.join("card-case"), "idle")?;
            let idle = board(&home, "tick")?;
            // Backdate the real holder's stamp instead of waiting 30 minutes.
            let lock = pickup_lock_path(&home);
            let stamp = fs::read_to_string(&lock)?;
            let fields: Vec<&str> = stamp.split_ascii_whitespace().collect();
            let [pid, start, acquired, kind] = fields.as_slice() else {
                return Err(io::Error::other("invalid pickup stamp"));
            };
            let acquired: u64 = acquired.parse().map_err(io::Error::other)?;
            let overdue = acquired
                .checked_sub(1_801_000_000_000)
                .map(|past| {
                    fs::write(lock, format!("{pid} {start} {past} {kind}\n"))?;
                    board(&home, "tick")
                })
                .transpose()?;
            Ok((tick, idle, overdue))
        })();
        let pid = holder.id();
        fs::write(root.join("card-case"), "running")?;
        fs::write(root.join("release-pickup"), [])?;
        let first = holder.wait_with_output()?;
        assert!(first.status.success(), "{first:?}");
        let (running, idle, overdue) = result?;
        let status = super::dash::pickup_status(&home)?;
        let decisions = status["recent"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing pickup decisions"))?;
        assert_eq!(
            decisions
                .iter()
                .filter(|row| row[1].as_str().is_some_and(|s| s.contains("already busy")))
                .count(),
            2 + usize::from(overdue.is_some())
        );
        assert!(status["lastPick"].is_null());
        let hand = format!("running · board pickup (held by pid {pid}, strm)\n");
        for (tick, expected) in [
            (running, "running · #42\n"),
            (idle, "running · board pickup\n"),
        ] {
            assert!(tick.status.success() && tick.stderr.is_empty(), "{tick:?}");
            assert_eq!(tick.stdout, if timer { expected } else { &hand }.as_bytes());
        }
        if let Some(tick) = overdue {
            assert!(tick.status.success() && tick.stderr.is_empty(), "{tick:?}");
            let expected = if timer {
                "running · board pickup\n".into()
            } else {
                format!(
                    "{} · close the holding session to release the lock\n",
                    hand.trim_end()
                )
            };
            assert_eq!(tick.stdout, expected.as_bytes());
        }
        assert!(!root.join("writes").exists());
    }
    Ok(())
}

#[test]
fn interrupted_run_keeps_origin_branch_and_counts_distinct_strikes_once() -> io::Result<()> {
    for (case, second) in [("interrupted", false), ("interrupted-second", true)] {
        let home = fixture()?;
        fs::write(home.path().join("card-case"), case)?;
        fixture_checkout(home.path())?;
        let origin = home.path().join("origin");
        assert!(std::process::Command::new("/usr/bin/git")
            .current_dir(&origin)
            .args(["branch", "card/42"])
            .status()?
            .success());
        for _ in 0..2 {
            let output = board(&home, "tick")?;
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let report = fs::read_to_string(home.path().join("fixture-diagnostics"))?;
        assert!(report.contains("Run interrupted") && report.contains("/tree/card/42"));
        assert_eq!(
            report.contains("repository owner approval required"),
            second
        );
        assert_eq!(
            fs::read_to_string(home.path().join("writes"))?,
            "report\nagent:blocked\nblocked\nremoved-running\n"
        );
        assert_eq!(
            remote_note(&origin, "card/42")?.as_deref(),
            Some("before\n")
        );
    }
    Ok(())
}

#[test]
fn tick_leaves_a_run_claimed_on_another_machine_alone() -> io::Result<()> {
    for case in ["interrupted-elsewhere", "interrupted-colleague"] {
        let home = fixture()?;
        fs::write(home.path().join("card-case"), case)?;
        let output = board(&home, "tick")?;
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "running · #42 · claimed on another machine\n",
            "{case}"
        );
        assert!(!home.path().join("writes").exists(), "{case}");
    }
    Ok(())
}

#[test]
fn hand_start_is_not_recovered_as_an_automated_run() -> io::Result<()> {
    let home = fixture()?;
    let start = board_command(&home, "start").arg("42").output()?;
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    let tick = board(&home, "tick")?;
    assert!(
        tick.status.success(),
        "{}",
        String::from_utf8_lossy(&tick.stderr)
    );
    assert_eq!(
        fs::read_to_string(home.path().join("writes"))?,
        "claim\nagent:running\nrunning\nremoved-ready\n"
    );
    Ok(())
}

#[test]
fn trusted_ready_card_that_fails_lint_reports_blocked_and_consumes_only_this_event(
) -> io::Result<()> {
    let home = fixture()?;
    fs::write(home.path().join("card-case"), "trusted")?;
    let output = board(&home, "tick")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(home.path().join("writes"))?,
        "report\nagent:blocked\nblocked\nremoved-ready\n"
    );
    let status = super::dash::pickup_status(&home)?;
    assert!(status["outcome"]
        .as_str()
        .is_some_and(|s| s.contains("#42 blocked before claim")));
    assert!(status["lastPick"].is_null());
    let again = board(&home, "tick")?;
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(
        fs::read_to_string(home.path().join("writes"))?,
        "report\nagent:blocked\nblocked\nremoved-ready\n"
    );
    Ok(())
}

#[test]
fn owner_retry_approval_restarts_strikes_without_discarding_history() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "retry-approval")?;
    let strike = |event| {
        serde_json::json!({
            "body": format!("⚡ Storm → reviewer · REPORT ⛔\n<!-- storm-board-report -->\n<!-- strm-run:{event} -->\n<!-- strm-strike -->"),
            "user": {"login": "builder"},
        })
    };
    let approve = |login, date| {
        serde_json::json!({
            "body": "Approve retry\nOne more attempt\n<!-- storm-board-report -->\n<!-- strm-run:43 -->",
            "created_at": date,
            "user": {"login": login},
        })
    };
    let history = root.join("retry-comments");
    let mut comments = vec![
        approve("fixture", "2025-12-30T00:00:00Z"),
        strike(39),
        strike(40),
        approve("builder", "2025-12-31T00:00:00Z"),
        serde_json::json!({
            "body": "Approve retry later", "user": {"login": "fixture"},
            "created_at": "2025-12-31T00:01:00Z",
        }),
    ];
    fs::write(&history, serde_json::to_vec(&comments)?)?;
    let blocked = board(&home, "tick")?;
    assert!(blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stdout).contains("two failed runs"));
    assert!(!root.join("writes").exists());

    comments.push(approve("FiXtUrE", "2026-01-02T00:00:00Z"));
    fs::write(&history, serde_json::to_vec(&comments)?)?;
    fs::write(root.join("omit-owner"), "")?;
    let untrusted = board(&home, "tick")?;
    assert!(untrusted.status.success(), "{untrusted:?}");
    assert!(String::from_utf8_lossy(&untrusted.stdout).contains("two failed runs"));
    assert!(!root.join("writes").exists());
    fs::remove_file(root.join("omit-owner"))?;
    let stale = board(&home, "tick")?;
    assert!(stale.status.success(), "{stale:?}");
    assert!(String::from_utf8_lossy(&stale.stdout).contains("fresh Ready label"));
    assert!(!root.join("writes").exists());
    fs::write(root.join("retry-ready"), "")?;
    let resumed = board(&home, "tick")?;
    assert!(resumed.status.success(), "{resumed:?}");
    assert_eq!(
        fs::read_to_string(root.join("writes"))?,
        "report\nagent:blocked\nblocked\nremoved-ready\n"
    );
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    assert!(
        report.contains("<!-- strm-strike -->") && !report.contains("Second failed run"),
        "{report}"
    );
    Ok(())
}

#[test]
fn board_lint_accepts_inline_and_ignores_legacy_complexity() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "lint-model")?;
    for (body, note) in [
        ("", false),
        ("## Model\nagents: none\n", false),
        ("## Complexity\nNot a routing setting\n", true),
        ("## Complexity\n", true),
        ("## Complexity: Standard\n", true),
        (
            "<!--\n## Complexity\n-->\n```md\n## Complexity\n```\n",
            false,
        ),
    ] {
        fs::write(root.join("lint-model"), body)?;
        let output = board_command(&home, "lint").arg("42").output()?;
        assert!(output.status.success(), "{body:?}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("PASS: card meets board rule"), "{stdout}");
        assert_eq!(
            stdout.contains("legacy ## Complexity is ignored"),
            note,
            "{stdout}"
        );
    }
    for (body, error) in [
        ("## Model\nagents: always\n", "must be `agents: none`"),
        (
            "## Model\nagents: none\nagents: none\n",
            "listed more than once",
        ),
    ] {
        fs::write(root.join("lint-model"), body)?;
        let output = board_command(&home, "lint").arg("42").output()?;
        assert!(!output.status.success(), "{body:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{output:?}"
        );
    }
    Ok(())
}

#[test]
fn board_tool_finishes_inline_or_delegates_to_an_approved_model() -> io::Result<()> {
    let home = TempHome::new();
    let root = home.path();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../controller");
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/review-worker.mjs");
    for phase in ["finish", "inline", "empty-roster", "review"] {
        let scratch = root.join(phase);
        fs::create_dir(&scratch)?;
        let card = scratch.join("card.json");
        fs::write(&card, "{\"number\":42}")?;
        let options = serde_json::json!({
            "resourceRoot": scratch,
            "skillRoot": scratch,
            "specialists": source.join("specialists"),
            "disabledProviders": [],
            "roles": {},
            "task": {"agentModelOverrides": if phase == "empty-roster" {
                serde_json::json!({})
            } else {
                serde_json::json!({"reviewer-b": "openai-codex/card-pinned,openai-codex/fixture"})
            }},
            "mcp": {"allowedServers": [false]},
            "expectedSkills": [],
        });
        let delegates = if phase == "inline" {
            String::new()
        } else {
            serde_json::json!({
                "argv": ["/usr/bin/node", fixture],
                "deadline": u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_err(io::Error::other)?.as_millis() + 10_000).map_err(io::Error::other)?,
                "budget": null,
            }).to_string()
        };
        let output = fixture_command("/usr/bin/node", &home)
            .args([
                fixture.as_os_str(),
                source.join("lib/storm-board-tool.mjs").as_os_str(),
                phase.as_ref(),
            ])
            .env("STRM_BOARD_CHECKOUT", &scratch)
            .env("STRM_BOARD_BWRAP", "/usr/bin/true")
            .env("STRM_BOARD_SCAN", "/usr/bin/true")
            .env("STRM_BOARD_TASK", card)
            .env("STRM_BOARD_OPTIONS", options.to_string())
            .env("STRM_BOARD_PARENT_MODEL", "openai-codex/card-pinned:high")
            .env("STRM_BOARD_DELEGATES", delegates)
            .env("STRM_BOARD_FINISH", scratch.join("finish"))
            .env("STRM_BOARD_TOOL_READY", scratch.join("ready"))
            .output()?;
        assert!(output.status.success(), "{phase}: {output:?}");
    }
    Ok(())
}

#[test]
fn owner_rule_controls_both_lint_and_preclaim() -> io::Result<()> {
    let home = fixture()?;
    fs::write(home.path().join("card-case"), "custom-rule")?;
    let pack = home.path().join("data/storm/packs/board");
    fs::create_dir_all(&pack)?;
    fs::write(pack.join("contract.yml"), "card_rule: rules/fixture.json\n")?;
    fs::create_dir(pack.join("rules"))?;
    let rule = pack.join("rules/fixture.json");
    let write_rule = |minimum| {
        fs::write(
            &rule,
            format!(
                r#"{{"version":1,"sections":[
      {{"name":"Evidence","required":true,"kind":"text"}},
      {{"name":"Checks","required":true,"kind":"checklist","minimum":{minimum}}}
    ]}}"#
            ),
        )
    };
    let lint = || board_command(&home, "lint").arg("42").output();
    write_rule(1)?;
    let accepted = lint()?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    write_rule(2)?;
    let rejected = lint()?;
    assert!(!rejected.status.success());
    let verdict = "Checks needs at least 2 checklist items";
    assert!(String::from_utf8_lossy(&rejected.stderr).contains(verdict));
    let tick = board(&home, "tick")?;
    assert!(
        tick.status.success(),
        "{}",
        String::from_utf8_lossy(&tick.stderr)
    );
    assert!(fs::read_to_string(home.path().join("fixture-diagnostics"))?.contains(verdict));
    assert_eq!(
        fs::read_to_string(home.path().join("writes"))?,
        "report\nagent:blocked\nblocked\nremoved-ready\n"
    );
    Ok(())
}

pub(super) const REVIEW_SETTINGS: &str = r##"providers: all
models:
  orchestrator: openai-codex/fixture
  coder1: openai-codex/fixture
  reviewer: anthropic/opus
  reviewer-b: 'openai-codex/card-pinned,openai-codex/fixture'
board:
  repo: fixture/board
  project: Test Board
  max_cost: '1'
  source_paths: [src]
  private_roots: [private]
  required_checks:
    - {repo: fixture/board, cwd: src, argv: ["./check.sh"]}
"##;

fn fixture_bwrap(root: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let bwrap = std::path::Path::new("/usr/bin/bwrap");
    let owner = fs::metadata(bwrap)?.uid();
    // The HQ sandbox sees host root as unmapped.
    if owner != 0 && owner != rustix::process::geteuid().as_raw() {
        let owned = root.join("bin/bwrap");
        fs::copy(bwrap, &owned)?;
        fs::set_permissions(owned, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(super) fn ready_review_fixture_with_binary(
    home: &TempHome,
    binary: &std::path::Path,
) -> io::Result<()> {
    fixture_setup(home)?;
    let root = home.path();
    fixture_bwrap(root)?;
    fs::write(root.join("card-case"), "worker-reviewer-fallback")?;
    fs::write(
        root.join("review-worker.mjs"),
        include_bytes!("../fixtures/review-worker.mjs"),
    )?;
    fixture_checkout(root)?;
    let skill = root.join("data/storm/skills/fixture-flow");
    fs::create_dir_all(&skill)?;
    fs::write(
        skill.join("SKILL.md"),
        r#"---
name: fixture-flow
description: Isolated test workflow.
---
```storm-board-workflow
{"base":"main","branch":"card/{number}","target":"main","integrate":"rebase","delete_branch":true}
```
"#,
    )?;
    if root.join("data/storm-next/current").exists() {
        fixture_executable(&root.join("bin/fixture-worker"), WORKER)?;
    } else {
        fixture_tool(&root.join("data/storm/tools/omp/19.4.8/omp"), WORKER)?;
    }
    let mut command = fixture_command(binary, home);
    command.args(["board", "tick"]);
    command
        .env_clear()
        .envs(super::coverage_output())
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PI_CODING_AGENT_DIR", root.join("omp"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("LANG", "C.UTF-8");
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "board tick failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let auto = root.join("state/storm/board/auto");
    let generation = fs::read_to_string(auto.join("current"))?;
    let events = fs::read_to_string(auto.join(generation.trim()).join("events.log"))?;
    assert!(
        events
            .split_once("waiting: board run #42\n")
            .is_some_and(|(_, remaining)| remaining.lines().any(|line| line == "Card finished")),
        "{events}"
    );
    let writes = fs::read_to_string(root.join("writes"))?;
    if writes != "claim\nagent:running\nrunning\nremoved-ready\npublishing\nreport\nagent:review\nreview\nremoved-running\n" {
        return Err(io::Error::other(format!(
            "board did not complete Ready→Running→REPORT→Review: {writes}\n{}\n{}",
            fs::read_to_string(root.join("fixture-diagnostics")).unwrap_or_default(),
            fs::read_to_string(root.join("review-fixture-error")).unwrap_or_default()
        )));
    }
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    let selected_skills = if root.join("use-bundled-skills").exists() {
        "- Selected skills: autonomous-execution, board, trunk-based-dev"
    } else {
        "- Selected skills: autonomous-execution, board, fixture-flow"
    };
    if !report.lines().any(|line| line == selected_skills) {
        return Err(io::Error::other(format!(
            "unexpected selected skills in REPORT (expected {selected_skills:?}): {report}"
        )));
    }
    if !report.contains("Review: AGREE")
        || !report.contains("Execution: orchestrator openai-codex/card-pinned [effort high] (card)")
        || !report.contains("Delegation completed: 1; roles: reviewer-b")
        || !report.contains("reviewer-b reviewed with openai-codex/fixture")
        || !report.contains("Offline check: ./check.sh (passed)")
        || remote_note(&root.join("origin"), "main")?.as_deref() != Some("after\n")
        || remote_note(&root.join("origin"), "card/42")?.is_some()
    {
        return Err(io::Error::other(format!(
            "review or signed-in fallback was not visible in the report: {report}"
        )));
    }
    Ok(())
}

#[test]
fn unavailable_card_model_reports_catalog_miss_before_worker_launch() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "worker-model-unavailable")?;
    fs::write(
        root.join("config/storm/storm.yml"),
        format!("version: 1\nupdate: {{on_start: off}}\n{REVIEW_SETTINGS}"),
    )?;
    let skill = root.join("data/storm/skills/fixture-flow");
    fs::create_dir_all(&skill)?;
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: fixture-flow\ndescription: Isolated test workflow.\n---\n\
         ```storm-board-workflow\n\
         {\"base\":\"main\",\"branch\":\"card/{number}\",\"target\":\"main\",\"integrate\":\"rebase\",\"delete_branch\":true}\n\
         ```\n",
    )?;
    fixture_tool(&root.join("data/storm/tools/omp/19.4.8/omp"), WORKER)?;

    let tick = board(&home, "tick")?;
    assert!(
        tick.status.success(),
        "{}",
        String::from_utf8_lossy(&tick.stderr)
    );
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    assert!(
        report.contains("Model openai-codex/unavailable not in OMP 19.4.8's catalog"),
        "{report}"
    );
    assert!(!root.join("worker-starts").exists());
    assert_eq!(
        fs::read_to_string(root.join("writes"))?,
        "report\nagent:blocked\nblocked\nremoved-ready\n"
    );
    Ok(())
}

#[test]
fn cargo_preflight_failure_blocks_without_spending_another_strike() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fixture_checkout(root)?;
    fs::write(root.join("card-case"), "worker-cargo-unavailable")?;
    fs::write(
        root.join("config/storm/storm.yml"),
        format!("version: 1\nupdate: {{on_start: off}}\n{REVIEW_SETTINGS}"),
    )?;
    let skill = root.join("data/storm/skills/fixture-flow");
    fs::create_dir_all(&skill)?;
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: fixture-flow\ndescription: Isolated test workflow.\n---\n\
         ```storm-board-workflow\n\
         {\"base\":\"main\",\"branch\":\"card/{number}\",\"target\":\"main\",\"integrate\":\"rebase\",\"delete_branch\":true}\n\
         ```\n",
    )?;
    fixture_tool(&root.join("data/storm/tools/omp/19.4.8/omp"), WORKER)?;
    let cache_home = root.join("cache");
    let cache = cache_home.join("storm/board-cargo/fixture/board");
    fs::create_dir_all(&cache)?;
    fs::write(cache.join("config.toml"), "")?;
    let tick = || {
        board_command(&home, "tick")
            .env("XDG_CACHE_HOME", &cache_home)
            .output()
    };
    assert!(
        !tick()?.status.success(),
        "fixture did not interrupt the Blocked move"
    );
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    assert!(
        report.contains("Board Cargo cache contains non-registry files"),
        "{report}"
    );
    assert!(
        !report.contains("strm-strike") && !report.contains("Second failed run"),
        "{report}"
    );
    let recovery = tick()?;
    assert!(recovery.status.success(), "{recovery:?}");
    let writes = fs::read_to_string(root.join("writes"))?;
    assert!(
        writes.ends_with("blocked-failed\nblocked\nremoved-running\n"),
        "{writes}"
    );
    assert!(
        !writes.contains("agent:review") && !root.join("pushes").exists(),
        "{writes}"
    );
    let status = board(&home, "status")?;
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        status.contains("\nLast pick: ")
            && status.contains("Picked #42")
            && status.contains(
                "\n#42 · Blocked · Fixture · Board Cargo cache contains non-registry files"
            ),
        "{status}"
    );
    Ok(())
}

#[test]
fn whole_flow_ready_event_reports_review_with_signed_in_reviewer_fallback() -> io::Result<()> {
    let home = TempHome::new();
    let config = home.path().join("config/storm");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("storm.yml"),
        format!("version: 1\nupdate: {{on_start: off}}\n{REVIEW_SETTINGS}"),
    )?;
    let root = home.path();
    fs::write(root.join("leave-refused-scratch"), [])?;
    ready_review_fixture_with_binary(&home, std::path::Path::new(env!("CARGO_BIN_EXE_strm")))?;
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    assert!(
        report.contains(
            "Dropped untracked scratch paths: .card96-before, outside/before, src/.drafts"
        ),
        "{report}"
    );
    let landed = std::process::Command::new("/usr/bin/git")
        .current_dir(root.join("origin"))
        .env_clear()
        .args(["diff", "--name-status", "main^", "main"])
        .output()?;
    assert!(landed.status.success(), "{landed:?}");
    assert_eq!(landed.stdout, b"M\tsrc/note\n");
    Ok(())
}

#[test]
fn epic_lands_one_milestone_then_blocks_after_two_failures() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fixture_bwrap(root)?;
    fixture_checkout(root)?;
    let origin = root.join("origin");
    let git = |args: &[&str]| -> io::Result<String> {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(&origin)
            .env_clear()
            .args(args)
            .output()?;
        assert!(output.status.success(), "{args:?}: {output:?}");
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    git(&["switch", "-c", "card/42"])?;
    fs::write(origin.join("src/note"), "superseded draft\n")?;
    let old_milestone = "1".repeat(64);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qam",
        "Superseded milestone",
        "-m",
        &format!("Storm-Milestone: {old_milestone}"),
    ])?;
    let old = git(&["rev-parse", "card/42"])?;
    git(&["switch", "main"])?;
    git(&["branch", "card/42-1111111", "main"])?;
    let archive_collision = git(&["rev-parse", "main"])?;
    fs::write(root.join("card-case"), "worker-epic")?;
    fs::write(
        root.join("config/storm/storm.yml"),
        format!(
            "version: 1\nupdate: {{on_start: off}}\n{}",
            REVIEW_SETTINGS.replace("  orchestrator: openai-codex/fixture\n", "")
        ),
    )?;
    fs::create_dir(root.join("omp"))?;
    fs::write(
        root.join("omp/mcp.json"),
        r#"{"mcpServers":{"safe-local":{"command":"true"},"denied-remote":{"command":"true"}}}"#,
    )?;
    let skill = root.join("data/storm/skills/trunk-based-dev");
    fs::create_dir_all(&skill)?;
    fs::write(
        skill.join("SKILL.md"),
        include_str!("../../../controller/catalog/skills/trunk-based-dev/SKILL.md"),
    )?;
    fixture_tool(&root.join("data/storm/tools/omp/19.4.8/omp"), WORKER)?;
    let body = root.join("epic-body");
    fs::write(&body, "## Goal\nUpdate the fixture.\n## What\nCompeting instructions\n## Model\nagents: none\n## Journey\n**Stage 1: Setup**\n- [x] Already done\n  - Earlier milestone details\n<!--\n- [ ] Not a milestone\n-->\n**Stage 2: Playbook** (from #79)\n- [ ] Land the first item\n  <!--\n  - [ ] Disabled nested action\n  -->\n  - [ ] Include the nested action\n    Further instructions for first only.\n  - Replace the literal `<!--` marker.\n\n  ## Skills\n  not-a-workflow-skill\n  ```html\n  <!-- literal example -->\n  ```\n**Stage 3: Later**\n- [ ] Fail the second item\n  - Second only details\n## Done when (this run: all)\nBroad acceptance to exclude\n## Skills\ntrunk-based-dev\n")?;
    let tick = || -> io::Result<String> {
        let output = board(&home, "tick")?;
        assert!(output.status.success(), "{output:?}");
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    fs::write(root.join("lose-epic-update-response"), "")?;
    let interrupted = board(&home, "tick")?;
    assert!(
        !interrupted.status.success(),
        "{interrupted:?}\n{}",
        fs::read_to_string(root.join("fixture-diagnostics")).unwrap_or_default()
    );
    assert!(tick()?.contains("running · #42"));
    let landed = std::process::Command::new("/usr/bin/git")
        .current_dir(&origin)
        .args(["rev-parse", "main"])
        .output()?;
    assert!(landed.status.success(), "{landed:?}");
    let sha = String::from_utf8_lossy(&landed.stdout);
    let after = fs::read_to_string(&body)?;
    assert!(
        after.contains(&format!(
            "- [x] Land the first item\n  - Landed `{}`.",
            sha.trim()
        )),
        "{after}\n{}\n{}",
        fs::read_to_string(root.join("fixture-diagnostics")).unwrap_or_default(),
        fs::read_to_string(root.join("writes")).unwrap_or_default(),
    );
    assert!(after.contains("- [ ] Fail the second item"), "{after}");
    assert_eq!(after.matches("  - Landed `").count(), 1);
    assert!(
        after.contains(
            "  - Finding: fixture follow-up\n  <details><summary>Details</summary>\n\n  <!--\n"
        ) && after.contains("  ```\n\n  </details>\n**Stage 3: Later**"),
        "{after}"
    );
    assert!(
        after.contains("<!--\n- [ ] Not a milestone\n-->"),
        "{after}"
    );
    assert!(
        fs::read_to_string(root.join("writes"))?.ends_with("agent:ready\nready\nremoved-running\n")
    );
    assert_eq!(remote_note(&origin, "main")?.as_deref(), Some("after\n"));
    assert_eq!(git(&["rev-parse", "card/42-11111111"])?, old);
    assert_eq!(git(&["rev-parse", "card/42-1111111"])?, archive_collision);
    assert_eq!(
        remote_note(&origin, "card/42-11111111")?.as_deref(),
        Some("superseded draft\n")
    );
    assert_eq!(remote_note(&origin, "card/42")?, None);
    assert!(!fs::read_to_string(root.join("writes"))?.contains("follow-up"));
    assert!(tick()?.contains("processed · #42"));
    assert!(fs::read_to_string(root.join("fixture-diagnostics"))?
        .contains("next tick will retry this milestone"));
    assert_eq!(
        remote_note(&origin, "card/42")?.as_deref(),
        Some("unfinished\n")
    );
    assert_eq!(
        git(&["diff", "--name-status", "main", "card/42"])?,
        "M\tsrc/note\nD\tsrc/retry-obsolete"
    );
    assert!(tick()?.contains("processed · #42"));
    assert!(fs::read_to_string(root.join("fixture-diagnostics"))?
        .contains("Second failed run on this milestone"));
    let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
    assert!(
        report.contains("Refused paths: src/AGENTS.md, src/old-dir"),
        "{report}"
    );
    assert_eq!(
        git(&["diff", "--name-status", "main", "card/42"])?,
        "M\tsrc/note"
    );
    assert_eq!(
        remote_note(&origin, "card/42")?.as_deref(),
        Some("retried unfinished\n")
    );
    let writes = fs::read_to_string(root.join("writes"))?;
    assert!(
        writes.ends_with("agent:blocked\nblocked\nremoved-running\n"),
        "{writes}"
    );
    assert!(tick()?.contains("idle"));
    assert_eq!(fs::read_to_string(root.join("writes"))?, writes);
    assert_eq!(fs::read_to_string(body)?, after);
    assert_eq!(remote_note(&origin, "main")?.as_deref(), Some("after\n"));
    let status = super::dash::pickup_status(&home)?;
    let decisions = status["recent"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing pickup decisions"))?;
    assert_eq!(decisions.len(), 5);
    assert!(decisions[4][1]
        .as_str()
        .is_some_and(|s| s.contains("Picked #42")
            && s.contains("oldest eligible Ready")
            && s.contains("2/3")));
    assert!(decisions[3][1]
        .as_str()
        .is_some_and(|s| s.contains("No pick") && s.contains("#42 already running")));
    assert!(status["lastPick"][1]
        .as_str()
        .is_some_and(|s| s.contains("Picked #42") && s.contains("3/3")));
    assert_eq!(status["session"]["count"], 3);
    assert_eq!(status["session"]["label"], "Epic #42 · fixture/board");
    fs::write(
        root.join("config/storm/storm.yml"),
        "version: 1\nboard: {paused: true}\n",
    )?;
    for _ in 0..25 {
        assert!(tick()?.contains("paused"));
    }
    let idle = super::dash::pickup_status(&home)?;
    assert_eq!(idle["lastPick"], status["lastPick"]);
    assert!(idle["outcome"]
        .as_str()
        .is_some_and(|s| s.contains("paused")));
    let output = std::process::Command::new("/usr/bin/git")
        .current_dir(&origin)
        .args(["diff", "--name-status", archive_collision.as_str(), "main"])
        .output()?;
    assert!(output.status.success());
    assert_eq!(output.stdout, b"M\tsrc/note\nD\tsrc/obsolete\n");
    Ok(())
}
#[test]
fn foreground_auto_filters_stories_and_returns_to_waiting_after_landing() -> io::Result<()> {
    worker_cases(&["worker-focused"])
}

#[test]
#[ignore = "CI: real OMP in a loopback-only network namespace"]
fn pinned_omp_auto_returns_terminal_to_the_same_chat() -> io::Result<()> {
    let home = fixture()?;
    let root = home.path();
    fs::write(root.join("card-case"), "worker-focused")?;
    fs::write(root.join("config/storm/storm.yml"), "version: 1\nupdate: {on_start: off}\nproviders: all\nboard: {repo: fixture/board, project: Test Board}\n")?;
    let agent = root.join(".omp/agent");
    fs::create_dir_all(&agent)?;
    fs::write(
        agent.join("models.yml"),
        r#"{"providers":{"openai-codex":{"api":"openai-completions","baseUrl":"http://127.0.0.1:1/v1","apiKey":"fixture","models":[{"id":"card","name":"Fixture","contextWindow":128000,"maxTokens":4000}]}}}"#,
    )?;
    fixture_tool(
        &super::pinned_omp_wrapper(&home)?,
        "#!/bin/sh\nexec \"$STRM_PINNED_OMP\" \"$@\"\n",
    )?;
    let output = foreground_auto(&home, true)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.join("writes").exists());
    Ok(())
}

fn foreground_auto(home: &TempHome, chat: bool) -> io::Result<Output> {
    let mut command = fixture_command("python3", home);
    if chat {
        command
            .env(
                "STRM_PINNED_OMP",
                std::env::var_os("STRM_PINNED_OMP")
                    .ok_or_else(|| io::Error::other("Missing pinned OMP"))?,
            )
            .env("OMP_SKIP_SETUP", "1")
            .env_remove("PI_CODING_AGENT_DIR");
    }
    command
        .env("PATH", format!("{}/bin:/usr/bin:/bin", home.path().display()))
        .env("COLORTERM", "truecolor")
        .args(["-c", r#"
import os, pty, select, signal, subprocess, sys, termios, time
from pathlib import Path
binary = sys.argv[1]
chat = sys.argv[2] == 'chat'
pid, fd = pty.fork()
if not pid:
    termios.tcsetwinsize(0, (30, 98))
    args = ['--new', '--model', 'openai-codex/card'] if chat else []
    os.execv(binary, [binary, 'ai', *args])
pending = b''
def see(expected, timeout=12):
    global pending
    deadline = time.monotonic() + timeout
    while expected not in pending:
        if not select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
            states = [s for s in (b'No pick', b'Paused', b'Board unavailable', b'Blocked', b'Pickup stopped', b'Run interrupted', b'board changed', b'before claim', b'Failed') if s in pending]
            raise AssertionError((expected, states))
        pending += os.read(fd, 8192)
        assert b'fixture private tool payload' not in pending
    before, _, pending = pending.partition(expected)
    return before
def send(keys):
    os.write(fd, keys)
try:
    if chat:
        see(b'Fixture')
        send(b'/auto epic 51')
        time.sleep(0.1)
        send(b'\r')
        see(b'Enter Start')
        see(b'epic 51')
        send(b'\r')
        see(b'No pick')
        see(b'Next check in')
        send(b'\x1b')
        see(b'Fixture')
        send(b'/auto any')
        time.sleep(0.1)
        send(b'\r')
        see(b'Enter Start')
        see(b'any')
        send(b'\x1b')
        see(b'Fixture')
        sys.exit(0)
    assert b'Auto session' in see(b'Choice [1]: ')
    send(b'4\r')
    see(b'Auto-pick')
    send(b'0\r')
    see(b'positive epic number')
    send(b'epic #52\r')
    see(b'Epic unavailable')
    see(b'Paused')
    send(b'f')
    see(b'Auto-pick')
    send(b'epic #51\r')
    see(b'Paused')
    send(b'p')
    see(b'No pick')
    see(b'Next check in 45s')
    a = see(b'Next check in 45s')
    b = see(b'Next check in 45s')
    assert b'38;2;' in a and a != b
    send(b'm')
    see(b'Motion off')
    Path('outage').touch()
    send(b'\r')
    see(b'Board unavailable')
    see(b'Next check in')
    Path('outage').unlink()
    send(b'\r')
    see(b'No pick')
    see(b'Next check in')
    send(b'p')
    see(b'Paused')
    tick = subprocess.run([binary, 'board', 'tick'], capture_output=True, timeout=6)
    assert tick.returncode == 0 and b'held by pid' in tick.stdout
    assert not Path('writes').exists()
    send(b'f')
    see(b'Auto-pick')
    send(b'53\r')
    see(b'Paused')
    send(b'p')
    see(b'board changed before claiming #42')
    see(b'Next check in')
    assert not Path('writes').exists()
    send(b'f')
    see(b'Auto-pick')
    Path('hold-list').touch()
    send(b'50\r')
    see(b'Checking')
    deadline = time.monotonic() + 8
    while not Path('pickup-held').exists():
        assert time.monotonic() < deadline
        time.sleep(0.02)
    send(b'p')
    see(b'Pausing after current work')
    Path('release-pickup').touch()
    assert b'Run interrupted' not in see(b'Paused')
    assert not Path('writes').exists()
    profile = Path('config/storm/storm.yml')
    saved = profile.read_text()
    profile.write_text(saved.replace('board:\n', 'board:\n  paused: true\n'))
    send(b'P')
    see(b'Automatic Board Pickup off')
    see(b'Paused')
    assert not Path('writes').exists()
    profile.write_text(saved)
    send(b'p')
    see(b'Picked #42')
    see(b'Running worker #42')
    see(b'Checks #42')
    see(b'Publishing #42')
    see(b'No pick', 20)
    see(b'Next check in')
    assert Path('writes').read_text().splitlines().count('claim') == 1
    Path('writes').rename('first-writes')
    Path('comments').rename('first-comments')
    Path('next-card').touch()
    send(b'\r')
    see(b'Picked #44')
    see(b'Running worker #44')
    send(b'p')
    see(b'Pausing after current work')
    see(b'Paused', 20)
    assert Path('writes').read_text().splitlines().count('claim') == 1
    send(b'f')
    see(b'Auto-pick')
    send(b'any\r')
    see(b'Any Ready story')
    see(b'Paused')
    send(b'p')
    see(b'No pick')
    see(b'Next check in')
    send(b'\x1b')
    see(b'Choice [1]: ')
    send(b'\x1b')
    assert os.waitpid(pid, 0)[1] == 0
    pid = 0
    assert termios.tcgetattr(fd)[3] & termios.ECHO
finally:
    if pid:
        os.killpg(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    os.close(fd)
"#])
        .arg(super::selected_binary())
        .arg(if chat { "chat" } else { "menu" })
        .output()
}

/// One test per story, so they run side by side and a failure names the story.
macro_rules! worker_stories {
    ($($name:ident: $case:literal,)*) => {
        mod worker_only_lands_a_reviewed_candidate_that_passes_owner_checks {
            $(
                #[test]
                fn $name() -> std::io::Result<()> {
                    super::worker_cases(&[$case])
                }
            )*
        }
    };
}

worker_stories! {
    approve: "worker-approve",
    takeover: "worker-takeover",
    unknown_push: "worker-unknown-push",
    unconfirmed_push: "worker-unconfirmed-push",
    cancel_publishing: "worker-cancel-publishing",
    abnormal_exit: "worker-abnormal-exit",
    finish_terminal: "worker-finish-terminal",
    rebase: "worker-rebase",
    revert: "worker-revert",
    reject: "worker-reject",
    missing_verdict: "worker-missing-verdict",
    conflicting_verdict: "worker-conflicting-verdict",
    cancel: "worker-cancel",
    checkpoint_kill: "worker-checkpoint-kill",
    mode: "worker-mode",
    check_fail: "worker-check-fail",
    check_tamper: "worker-check-tamper",
    host_check_pass: "worker-host-check-pass",
    host_check_fail: "worker-host-check-fail",
    ambiguous_status: "worker-ambiguous-status",
    edited: "worker-edited",
    edited_blocked: "worker-edited-blocked",
    provider_switch: "worker-provider-switch",
    provider_down: "worker-provider-down",
}

#[test]
fn closing_a_running_card_frees_the_queue() -> io::Result<()> {
    let home = fixture()?;
    fs::write(home.path().join("card-case"), "closed-running")?;
    for _ in 0..2 {
        let output = board(&home, "tick")?;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "idle · 0 ready\n");
        assert_eq!(
            fs::read_to_string(home.path().join("writes"))?,
            "done\nremoved-running\n"
        );
    }
    Ok(())
}

#[test]
#[ignore = "CI: real OMP in a loopback-only network namespace"]
fn pinned_omp_board_isolation() -> io::Result<()> {
    worker_cases(&["worker-pinned"])
}

fn worker_cases(cases: &[&str]) -> io::Result<()> {
    if std::env::var("STRM_BOARD_SANDBOX").as_deref() == Ok("1") {
        eprintln!("SKIP: the board worker landing scenario needs host Bubblewrap; runs on the host and in CI");
        return Ok(());
    }
    let nested = std::process::Command::new("/usr/bin/bwrap")
        .args([
            "--unshare-all",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--",
            "/usr/bin/true",
        ])
        .output()
        .is_ok_and(|output| output.status.success());
    if !nested {
        if std::env::var("STRM_BOARD_REQUIRE_HOST_SCENARIOS").as_deref() == Ok("1") {
            return Err(io::Error::other(
                "Board worker landing requires nested Bubblewrap",
            ));
        }
        eprintln!("SKIP: outer sandbox cannot host the trusted nested Bubblewrap board smoke");
        return Ok(());
    }
    for &case in cases {
        let pinned = if case == "worker-pinned" {
            let path = std::env::var_os("STRM_PINNED_OMP")
                .ok_or_else(|| io::Error::other("board requires pinned OMP"))?;
            Some(std::path::PathBuf::from(path))
        } else {
            None
        };
        let home = fixture()?;
        let root = home.path();
        fs::write(root.join("card-case"), case)?;
        fixture_bwrap(root)?;
        let host_check = case.starts_with("worker-host-check-");
        let settings = r#"version: 1
update: {on_start: off}
providers: all
models:
  orchestrator: openai-codex/fixture
  coder1: openai-codex/fixture
board:
  repo: fixture/board
  project: Test Board
  source_paths: [src]
  private_roots: [private]
  required_checks:
    - {repo: fixture/board, cwd: src, argv: [grep, -qx, after, note]}
"#;
        let settings = if case.starts_with("worker-provider-") {
            settings
                .replace(
                    "orchestrator: openai-codex/fixture",
                    "orchestrator: 'openai-codex/fixture,anthropic/fixture'",
                )
                .replace(
                    "project: Test Board",
                    "project: Test Board\n  max_cost: '1'",
                )
        } else {
            settings.to_owned()
        };
        let config = root.join("config/storm/storm.yml");
        if host_check {
            let upstream = env!("STRM_REPOSITORY");
            fs::write(root.join("host-repo"), upstream)?;
            let mut settings = settings
                .replace("fixture/board", upstream)
                .replace("source_paths: [src]", "source_paths: [src, strm]");
            settings.push_str(&format!(
                "    - {{repo: {upstream}, cwd: strm, argv: [\"./check.sh\"]}}\n"
            ));
            fs::write(config, settings)?;
        } else {
            fs::write(config, settings)?;
        }
        fs::create_dir(root.join("omp"))?;
        fs::write(
            root.join("omp/mcp.json"),
            r#"{"mcpServers":{"safe-local":{"command":"true"},"denied-remote":{"url":"https://invalid.invalid"}}}"#,
        )?;
        fixture_checkout(root)?;
        if matches!(case, "worker-rebase" | "worker-revert") {
            let origin = root.join("origin");
            let git = |args: &[&str]| -> io::Result<()> {
                let result = std::process::Command::new("/usr/bin/git")
                    .current_dir(&origin)
                    .args(args)
                    .output()?;
                assert!(
                    result.status.success(),
                    "{args:?}: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
                Ok(())
            };
            git(&["checkout", "-qb", "card/42"])?;
            fs::write(origin.join("src/note"), "after\n")?;
            git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qam",
                "Retained note",
            ])?;
            git(&["checkout", "-q", "main"])?;
            if case == "worker-rebase" {
                fs::write(origin.join("src/latest"), "new main\n")?;
                git(&["add", "src/latest"])?;
                git(&[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "commit",
                    "-qm",
                    "Advance main",
                ])?;
            }
        }
        if case == "worker-check-fail" {
            let config = root.join("config/storm/storm.yml");
            let mut text = fs::read_to_string(&config)?;
            text.push_str("    - {repo: fixture/board, cwd: src, argv: ['false']}\n");
            fs::write(&config, text)?;
        }
        if case == "worker-check-tamper" {
            let config = root.join("config/storm/storm.yml");
            let mut text = fs::read_to_string(&config)?;
            text.push_str("    - {repo: fixture/board, cwd: src, argv: [\"./check.sh\"]}\n");
            fs::write(&config, text)?;
        }
        if let Some(omp) = &pinned {
            fs::write(
                root.join("omp/mcp.json"),
                r#"{"mcpServers":{"safe-local":{"command":"python3","args":["src/mcp.py"]},"denied-remote":{"url":"https://invalid.invalid"}}}"#,
            )?;
            fs::write(
                root.join("fixture-omp-path"),
                omp.as_os_str().as_encoded_bytes(),
            )?;
        }
        let skill = root.join("data/storm/skills/fixture-flow");
        fs::create_dir_all(&skill)?;
        fs::write(
            skill.join("SKILL.md"),
            r#"---
name: fixture-flow
description: Isolated test workflow.
---
```storm-board-workflow
{"base":"main","branch":"card/{number}","target":"main","integrate":"rebase","delete_branch":true}
```
"#,
        )?;
        let worker = if pinned.is_some() {
            super::pinned_omp_wrapper(&home)?
        } else {
            root.join("data/storm/tools/omp/19.4.8/omp")
        };
        fixture_tool(&worker, WORKER)?;
        let mut command = board_command(&home, "tick");
        command
            .env_clear()
            .envs(super::coverage_output())
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("PI_CODING_AGENT_DIR", root.join("omp"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .env("LANG", "C.UTF-8");
        let output = if case == "worker-focused" {
            let output = foreground_auto(&home, false)?;
            if output.status.success() {
                let status = super::dash::pickup_status(&home)?;
                assert_eq!(status["session"]["label"], "Epic #50 · fixture/board");
                assert_eq!(
                    status["session"]["recent"][0][1],
                    "Story #44 · Worker finished"
                );
                assert_eq!(
                    status["session"]["recent"][1][1],
                    "Story #42 · Worker finished"
                );
                assert!(status["lastPick"][1]
                    .as_str()
                    .is_some_and(|s| s.contains("Picked #44") && s.contains("Epic #50")));
                assert_eq!(remote_note(&root.join("origin"), "card/44")?, None);
                assert!(fs::read_to_string(root.join("first-writes"))?.contains("agent:review"));
            }
            output
        } else if case == "worker-approve" {
            run_with_competing_pickup(&home, &mut command)?
        } else if case == "worker-takeover" {
            run_with_takeover(&home, &mut command)?
        } else {
            command.output()?
        };
        let stopped = matches!(
            case,
            "worker-cancel"
                | "worker-ambiguous-status"
                | "worker-checkpoint-kill"
                | "worker-unknown-push"
                | "worker-unconfirmed-push"
                | "worker-cancel-publishing"
                | "worker-takeover"
        );
        assert!(
            !root.join("worker-error").exists(),
            "{case}: {}",
            fs::read_to_string(root.join("worker-error")).unwrap_or_default()
        );
        let report = fs::read_to_string(root.join("fixture-diagnostics")).unwrap_or_default();
        assert_eq!(
            output.status.success(),
            !stopped,
            "{case}: {}\n{report}",
            String::from_utf8_lossy(&output.stderr)
        );
        let approved = matches!(
            case,
            "worker-approve"
                | "worker-focused"
                | "worker-rebase"
                | "worker-finish-terminal"
                | "worker-unknown-push"
                | "worker-host-check-pass"
                | "worker-provider-switch"
        );
        let writes = fs::read_to_string(root.join("writes"))?;
        let origin = root.join("origin");
        assert_eq!(
            remote_note(&origin, "main")?.as_deref(),
            Some(if approved { "after\n" } else { "before\n" }),
            "{case}: {report}"
        );
        if stopped {
            assert!(!writes.contains("report"), "{case}: {writes}");
            if case == "worker-takeover" {
                assert!(String::from_utf8_lossy(&output.stdout)
                    .contains("automatic publication stopped"));
                assert_eq!(remote_note(&origin, "card/42")?.as_deref(), Some("after\n"));
                assert!(!writes.contains("publishing"));
                let auto = root.join("state/storm/board/auto");
                let current = fs::read_to_string(auto.join("current"))?;
                assert!(auto.join(current.trim()).join("archived").exists());
                continue;
            }
            if case == "worker-unknown-push" {
                for _ in 0..2 {
                    let retry = board(&home, "tick")?;
                    assert!(
                        retry.status.success(),
                        "{}",
                        String::from_utf8_lossy(&retry.stderr)
                    );
                }
                let report = fs::read_to_string(root.join("fixture-diagnostics"))?;
                assert!(
                    report.contains("confirmed after interruption")
                        && !report.contains("strm-strike"),
                    "{report}"
                );
                assert_eq!(remote_note(&origin, "card/42")?, None);
                assert_eq!(
                    fs::read_to_string(root.join("pushes"))?
                        .lines()
                        .filter(|line| *line == "main")
                        .count(),
                    1
                );
                assert_eq!(
                    fs::read_to_string(root.join("writes"))?
                        .lines()
                        .filter(|line| *line == "report")
                        .count(),
                    1
                );
            } else if case == "worker-unconfirmed-push" {
                let retry = board(&home, "tick")?;
                assert!(!retry.status.success());
                assert!(
                    String::from_utf8_lossy(&retry.stdout).contains("Landing outcome is unknown")
                );
                assert_eq!(fs::read_to_string(root.join("writes"))?, writes);
                assert_eq!(
                    fs::read_to_string(root.join("pushes"))?
                        .lines()
                        .filter(|line| *line == "main")
                        .count(),
                    1
                );
                assert_eq!(remote_note(&origin, "card/42")?.as_deref(), Some("after\n"));
            } else if case == "worker-cancel-publishing" {
                assert!(writes.contains("publishing"));
                assert!(!fs::read_to_string(root.join("pushes"))?
                    .lines()
                    .any(|line| line == "main"));
                assert_eq!(remote_note(&origin, "card/42")?.as_deref(), Some("after\n"));
            } else if matches!(case, "worker-cancel" | "worker-checkpoint-kill") {
                assert_eq!(remote_note(&origin, "card/42")?.as_deref(), Some("after\n"));
                if case == "worker-checkpoint-kill" {
                    let retry = board(&home, "tick")?;
                    assert!(
                        retry.status.success(),
                        "{}",
                        String::from_utf8_lossy(&retry.stderr)
                    );
                    assert!(fs::read_to_string(root.join("fixture-diagnostics"))?
                        .contains("Run interrupted"));
                    assert_eq!(remote_note(&origin, "card/42")?.as_deref(), Some("after\n"));
                }
            } else {
                let retry = board(&home, "tick")?;
                assert!(
                    retry.status.success(),
                    "{}",
                    String::from_utf8_lossy(&retry.stderr)
                );
                assert!(fs::read_to_string(root.join("fixture-diagnostics"))?
                    .contains("Run interrupted"));
            }
            continue;
        }
        assert_eq!(
            writes.lines().filter(|line| *line == "report").count(),
            1,
            "{case}: {writes}"
        );
        if case == "worker-pinned" {
            assert!(
                report.contains("Fixture runtime receipt")
                    && report.contains("mcp_safe-local_probe")
                    && report.contains("MCP denied-remote: refused"),
                "{report}"
            );
            assert!(
                !root.join("pushes").exists(),
                "Evidence-only run pushed a ref"
            );
            continue;
        }
        if case == "worker-abnormal-exit" {
            assert!(report.contains("Last retained checkpoint:"), "{report}");
            assert_eq!(
                remote_note(&origin, "card/42")?.as_deref(),
                Some("before\n")
            );
            continue;
        }
        let requeued = "report\nagent:ready\nready\nremoved-running\n";
        if matches!(case, "worker-edited" | "worker-edited-blocked") {
            assert!(
                report.contains("The story changed during this run")
                    && !report.contains("strm-strike")
                    && writes.ends_with(requeued),
                "{report}\n{writes}"
            );
            let retry = board(&home, "tick")?;
            assert!(retry.status.success(), "{retry:?}");
            let landed = case == "worker-edited";
            assert_eq!(
                remote_note(&origin, "main")?.as_deref(),
                Some(if landed { "after\n" } else { "before\n" })
            );
            continue;
        }
        if case == "worker-provider-down" {
            assert!(
                report
                    .contains("openai-codex: usage limit reached; anthropic: sign-in was refused")
                    && !report.contains("private account text")
                    && !report.contains("strm-strike")
                    && writes.ends_with(requeued),
                "{report}\n{writes}"
            );
            let timer_tick = || {
                fixture_command("/usr/bin/bash", &home)
                    .env(
                        "PATH",
                        format!("{}:/usr/bin:/bin", root.join("bin").display()),
                    )
                    .args(["-c", "SYSTEMD_EXEC_PID=$$ exec \"$0\" board tick"])
                    .arg(super::selected_binary())
                    .output()
            };
            let waiting = timer_tick()?;
            assert_eq!(
                String::from_utf8_lossy(&waiting.stdout),
                "waiting · no AI provider available · next try in 60 min\n"
            );
            assert_eq!(fs::read_to_string(root.join("writes"))?, writes);
            // By hand it tries at once, then waits longer.
            assert!(board(&home, "tick")?.status.success());
            assert_eq!(
                fs::read_to_string(root.join("refused"))?,
                "openai-codex\nanthropic\n".repeat(2)
            );
            assert!(String::from_utf8_lossy(&timer_tick()?.stdout).contains("in 120 min"));
            continue;
        }
        if case == "worker-provider-switch" {
            assert!(
                report.contains("continued with anthropic/fixture"),
                "{report}"
            );
            assert_eq!(fs::read_to_string(root.join("refused"))?, "openai-codex\n");
        }
        assert!(
            report.contains("MCP safe-local: loaded"),
            "{case}: {report}"
        );
        assert_eq!(
            writes.contains("agent:review"),
            approved,
            "{case}: {report}"
        );
        assert_eq!(
            remote_note(&origin, "card/42")?.as_deref(),
            match case {
                "worker-approve"
                | "worker-focused"
                | "worker-rebase"
                | "worker-finish-terminal"
                | "worker-provider-switch"
                | "worker-host-check-pass" => None,
                "worker-mode" | "worker-revert" => Some("before\n"),
                _ => Some("after\n"),
            },
            "{case}: {report}"
        );
        if host_check {
            let evidence = if approved {
                "Offline check: ./check.sh (passed, including required host scenarios)"
            } else {
                "Offline acceptance check with required host scenarios failed: ./check.sh"
            };
            assert!(report.contains(evidence), "{case}: {report}");
            assert_eq!(writes.contains("publishing"), approved, "{case}: {writes}");
        }
        if approved {
            if case == "worker-rebase" {
                let output = std::process::Command::new("/usr/bin/git")
                    .current_dir(&origin)
                    .args(["show", "main:src/latest"])
                    .output()?;
                assert!(output.status.success());
                assert_eq!(output.stdout, b"new main\n");
            }
            assert!(
                report.contains("Follow-up #43") && report.contains("Offline check:"),
                "{report}"
            );
        } else {
            assert!(report.contains("/tree/card/42"), "{case}: {report}");
            if case == "worker-check-tamper" {
                assert!(
                    report.contains("Required ./check.sh must match"),
                    "{report}"
                );
            }
        }
        if case == "worker-approve" {
            assert_ordinary_context_clear(&home, &mut command)?;
        }
    }
    Ok(())
}

fn run_with_competing_pickup(
    home: &TempHome,
    command: &mut std::process::Command,
) -> io::Result<Output> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let root = home.path();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut first = command.spawn()?;
    let synchronized = (|| -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !root.join("worker-started").exists() {
            if first.try_wait()?.is_some() || Instant::now() >= deadline {
                return Err(io::Error::other("Auto fixture failed to start"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let previous = fs::read(root.join("writes"))?;
        let same = board_command(home, "tick")
            .env("XDG_STATE_HOME", root.join("hand-run-state"))
            .output()?;
        assert!(same.status.success(), "{same:?}");
        let expected = format!(
            "running · board pickup (held by pid {}, strm)\n",
            first.id()
        );
        assert_eq!(same.stdout, expected.as_bytes());
        assert!(same.stderr.is_empty());
        let profile = root.join("config/storm/storm.yml");
        let settings = fs::read_to_string(&profile)?;
        fs::write(&profile, settings.replace("fixture/board", "fixture/other"))?;
        let second = board(home, "tick");
        fs::write(&profile, settings)?;
        let second = second?;
        assert!(second.status.success(), "{second:?}");
        assert_eq!(second.stdout, expected.as_bytes());
        assert!(second.stderr.is_empty());
        assert_eq!(fs::read(root.join("writes"))?, previous);
        Ok(())
    })();
    fs::write(root.join("release-worker"), "")?;
    let output = first.wait_with_output()?;
    synchronized.map_err(|error| {
        io::Error::other(format!(
            "{error} ({}):\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    })?;
    Ok(output)
}

fn run_with_takeover(home: &TempHome, command: &mut std::process::Command) -> io::Result<Output> {
    use std::{
        io::{Read, Write},
        net::Shutdown,
        os::{fd::AsRawFd, unix::net::UnixStream},
        process::Stdio,
        time::{Duration, Instant},
    };
    let root = home.path().join("state/storm/board/auto");
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(8);
        let directory = loop {
            if let Ok(id) = fs::read_to_string(root.join("current")) {
                let path = root.join(id.trim());
                if path.join("control.sock").exists() {
                    let events = fs::read_to_string(path.join("events.log"))?;
                    if events.contains("waiting: board run #42") {
                        assert!(!events.contains("Sandbox tool running"));
                        assert!(!events.contains("fixture private tool payload"));
                        break fs::File::open(path)?;
                    }
                }
            }
            if child.try_wait()?.is_some() || Instant::now() >= deadline {
                return Err(io::Error::other("No running auto worker socket"));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let path = format!("/proc/self/fd/{}/control.sock", directory.as_raw_fd());
        for (line, expected) in [
            (b"/bash unsafe\n".as_slice(), "rejected\n"),
            (
                b"Please inspect the fixture note\n".as_slice(),
                "accepted\n",
            ),
        ] {
            let mut socket = UnixStream::connect(&path)?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            socket.write_all(line)?;
            socket.shutdown(Shutdown::Write)?;
            let mut reply = String::new();
            socket.read_to_string(&mut reply)?;
            if reply != expected {
                return Err(io::Error::other(format!(
                    "Unexpected auto response: {reply:?}"
                )));
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    result?;
    let id = fs::read_to_string(root.join("current"))?;
    let events = fs::read_to_string(root.join(id.trim()).join("events.log"))?;
    assert!(events.contains("Operator took over"));
    assert!(!events.contains("fixture private tool payload"));
    assert!(!events.contains("Please inspect"));
    Ok(output)
}

fn assert_ordinary_context_clear(
    home: &TempHome,
    command: &mut std::process::Command,
) -> io::Result<()> {
    let root = home.path();
    let auto = root.join("state/storm/board/auto");
    let identity = fs::read_to_string(auto.join("current"))?;
    fs::remove_file(root.join("writes"))?;
    fs::remove_file(root.join("comments"))?;
    fs::write(root.join("next-card"), "")?;
    let second = command.output()?;
    assert!(second.status.success(), "{second:?}");
    assert_eq!(fs::read_to_string(auto.join("current"))?, identity);
    let directory = auto.join(identity.trim()).join("transcripts");
    let transcript = fs::read_to_string(
        fs::read_dir(directory)?
            .next()
            .ok_or_else(|| io::Error::other("Missing auto transcript"))??
            .path(),
    )?;
    let (before, after) = transcript
        .split_once("reset_boundary")
        .ok_or_else(|| io::Error::other("Missing context boundary"))?;
    assert!(before.contains("Update the fixture."));
    assert!(after.contains("Different card: update the second fixture."));
    let events = fs::read_to_string(auto.join(identity.trim()).join("events.log"))?;
    let lines = events.lines().collect::<Vec<_>>();
    for (index, line) in lines.iter().enumerate() {
        assert!(
            !matches!(
                *line,
                "Model turn started" | "Sandbox tool running" | "Sandbox tool completed"
            ),
            "{events}"
        );
        if line.ends_with(" · starting") {
            let timestamp = lines
                .get(index + 1)
                .and_then(|next| next.strip_prefix("Started at "))
                .ok_or_else(|| io::Error::other("Missing auto session start timestamp"))?;
            timestamp
                .parse::<u64>()
                .map_err(|_| io::Error::other("Invalid auto session start timestamp"))?;
        }
    }
    Ok(())
}

fn remote_note(origin: &std::path::Path, branch: &str) -> io::Result<Option<String>> {
    let output = std::process::Command::new("/usr/bin/git")
        .env_clear()
        .current_dir(origin)
        .args(["show", &format!("refs/heads/{branch}:src/note")])
        .output()?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
}

fn fixture_executable(path: &std::path::Path, script: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, script)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn fixture_checkout(root: &std::path::Path) -> io::Result<()> {
    let repo = root.join("origin");
    fs::create_dir(&repo)?;
    let git = |args: &[&str]| -> io::Result<()> {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(&repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    git(&["init", "-q", "--initial-branch=main"])?;
    for (path, text) in [
        ("src/note", "before\n"),
        ("src/obsolete", "old source\n"),
        ("src/old-dir/keep", "tracked child\n"),
        ("src/AGENTS.md", "protected instructions\n"),
        ("private/canary", "not in worker\n"),
    ] {
        let path = repo.join(path);
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("missing fixture parent"))?,
        )?;
        fs::write(path, text)?;
    }
    fs::write(repo.join("src/mcp.py"), MCP_SERVER)?;
    let restored = repo.join("src/retry-obsolete");
    fs::write(&restored, b"fixture\0bytes")?;
    fs::set_permissions(restored, fs::Permissions::from_mode(0o700))?;
    fixture_executable(
        &repo.join("src/check.sh"),
        "#!/bin/sh\nset -eu\ntest \"$STRM_BOARD_SANDBOX\" = 1\ngrep -qx after note\n",
    )?;
    let case = fs::read_to_string(root.join("card-case"))?;
    if let Some(outcome) = case.strip_prefix("worker-host-check-") {
        let note = if outcome == "pass" { "after" } else { "before" };
        fixture_executable(
            &repo.join("strm/check.sh"),
            &format!("#!/bin/sh\nset -eu\ntest \"${{STRM_BOARD_SANDBOX:-}}\" != 1\ntest \"$STRM_BOARD_REQUIRE_HOST_SCENARIOS\" = 1\ngrep -qx {note} ../src/note\n"),
        )?;
    }
    git(&["add", "."])?;
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "Fixture base",
    ])?;
    git(&["config", "receive.denyCurrentBranch", "ignore"])?;
    fixture_executable(&root.join("bin/git"), GIT)
}

const GIT: &str = r#"#!/usr/bin/python3
import os, subprocess, sys
from pathlib import Path
args = sys.argv[1:]
root = Path(os.environ["HOME"])
cmd = ["/usr/bin/git"]
project_repo = (root / "host-repo").read_text() if (root / "card-case").read_text().startswith("worker-host-check-") else "fixture/board"
url = f"https://github.com/{project_repo}.git"
if any(op in args for op in ("clone", "fetch", "push", "ls-remote")):
    args = [str(root / "origin") if item in ("origin", url) and "clone" not in args else item for item in args]
    if "clone" in args:
        args[args.index(url)] = str(root / "origin")
    elif "ls-remote" not in args or Path.cwd() != Path("/"):
        override = subprocess.check_output(cmd + ["config", "--local", "--get", "remote.origin.url"], text=True).strip()
        assert override == url
    env = dict(os.environ, GIT_ALLOW_PROTOCOL="file")
    main_push = "push" in args and any(item.endswith(":refs/heads/main") for item in args)
    if main_push:
        assert "--atomic" in args
        assert any(item.startswith("--force-with-lease=refs/heads/main:") for item in args)
        branch = "card/44" if (root / "card-case").read_text() == "worker-focused" and (root / "next-card").exists() else "card/42"
        assert any(item.startswith(f"--force-with-lease=refs/heads/{branch}:") for item in args)
        assert f":refs/heads/{branch}" in args
        if (root / "card-case").read_text() == "worker-unconfirmed-push":
            with (root / "pushes").open("a") as log:
                log.write("main\n")
            raise SystemExit(1)
    subprocess.run(cmd + args, check=True, env=env)
    if "clone" in args:
        subprocess.run(cmd + ["-C", "publisher", "remote", "set-url", "origin", url], check=True)
    if "push" in args:
        with (root / "pushes").open("a") as log:
            log.write("main\n" if any(item.endswith(":refs/heads/main") for item in args) else "card\n")
        if (root / "card-case").read_text() == "worker-unknown-push" and any(item.endswith(":refs/heads/main") for item in args):
            raise SystemExit(1)
else:
    os.execv(cmd[0], cmd + args)
"#;

const WORKER: &str = r#"#!/usr/bin/python3
import json, os, subprocess, sys
from pathlib import Path

args = sys.argv[1:]
root = Path(os.environ["HOME"])
case = (root / "card-case").read_text()

def review_tool(phase):
    extension = next(args[i + 1] for i, arg in enumerate(args)
                     if arg == "--trusted-extension" and args[i + 1].endswith("/storm-board-tool.mjs"))
    result = subprocess.run(["/usr/bin/node", str(root / "review-worker.mjs"), extension, phase],
                            capture_output=True, text=True, timeout=12)
    if result.returncode:
        (root / "review-fixture-error").write_text(result.stderr)
        raise RuntimeError(result.stderr)
    return result.stdout

def frame(kind, **values):
    print(json.dumps({"type": kind, **values}), flush=True)

def request(kind):
    item = json.loads(sys.stdin.readline())
    assert item["type"] == kind, item
    return item

def response(item, **data):
    frame("response", id=item["id"], command=item["type"], success=True, data=data)

def start():
    assert args[args.index("--mode") + 1] == "rpc"
    tools = args[args.index("--tools") + 1].split(",")
    assert ("board_delegate" in tools) == (case not in ("worker-pinned", "worker-epic"))
    if case == "worker-reviewer-fallback":
        assert args[args.index("--model") + 1] == "openai-codex/card-pinned:high"
    if case == "worker-epic":
        assert args[args.index("--model") + 1] == "openai-codex/gpt-6.2-sol"
        assert args[args.index("--max-cost") + 1] == "1"
        assert not os.environ["STRM_BOARD_DELEGATES"]
    cwd = args[args.index("--cwd") + 1]
    directory = Path(args[args.index("--session-dir") + 1])
    sid = directory.parent.name
    resumed = "--resume" in args
    transcript = directory / f"2026-01-01T00-00-00-000Z_{sid}.jsonl"
    if resumed:
        assert Path(args[args.index("--resume") + 1]) == transcript
        assert json.loads(transcript.read_text().splitlines()[0])["cwd"] == cwd
    else:
        assert args[args.index("--session-id") + 1] == sid
    state = {"sessionId": sid, "messageCount": int(resumed), "isSettled": True}
    if resumed:
        state["sessionFile"] = str(transcript)
    response(request("get_state"), **state)
    if resumed and case not in ("worker-epic", "worker-focused"):
        response(request("clear_context"), droppedCount=1)
        state["messageCount"] = 0
        response(request("get_state"), **state)
    item = request("prompt")
    task = Path(os.environ["STRM_BOARD_TASK"]).read_text()
    assert json.loads(task)["tag"] == "auto" and item["message"].endswith(task)
    if case == "worker-focused":
        assert resumed == (root / "next-card").exists()
        assert json.loads(task)["number"] == (44 if resumed else 42)
        if resumed:
            history = transcript.read_text().splitlines()
            assert json.loads(history[0])["id"] == sid
            assert json.loads(history[1])["number"] == 42
            assert not any("reset_boundary" in line for line in history)
    if case == "worker-epic":
        assert resumed == ("Land the first item" not in json.loads(task)["body"])
        if resumed:
            history = transcript.read_text().splitlines()
            assert json.loads(history[0])["id"] == sid
            assert "Land the first item" in json.loads(history[1])["body"]
            assert not any("reset_boundary" in line for line in history)
    with transcript.open("a" if resumed else "x") as log:
        transcript.chmod(0o600)
        if not resumed:
            log.write(json.dumps({"type":"session", "id":sid, "cwd":cwd}) + "\n")
        if resumed and case not in ("worker-epic", "worker-focused"):
            log.write('{"type":"reset_boundary"}\n')
        log.write(task + "\n")
    response(item)
    return item

def finish(item):
    frame("prompt_result", id=item["id"], status="completed", agentInvoked=True, sessionSettled=True)
    assert not sys.stdin.read()

def retain():
    import time
    checkpoint = Path(os.environ["STRM_BOARD_CHECKPOINT"])
    pending = checkpoint.with_suffix(".request")
    pending.write_text('"fixture-edit"')
    pending.chmod(0o600)
    pending.rename(checkpoint)
    deadline = time.monotonic() + 10
    ack = checkpoint.with_suffix(".ack")
    while not ack.exists() and time.monotonic() < deadline:
        time.sleep(0.025)
    assert ack.read_text() == '"fixture-edit"'

def write_receipt(path, record):
    fd = os.open(os.environ[path], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as file:
        json.dump(record, file)

READY = {"skills":["autonomous-execution","board","fixture-flow"],"tools":["board_finish","board_shell","board_delegate"],
    "selectableAgents":["coder"],"mcp":[
    {"name":"safe-local","state":"loaded"},
    {"name":"denied-remote","state":"refused","reason":"Offline network boundary"}]}

if case == "worker-epic":
    READY["skills"] = ["autonomous-execution", "board", "trunk-based-dev"]
    READY["tools"].remove("board_delegate")
    READY["selectableAgents"] = []
if args[0] == "models":
    models = [{"provider":"openai-codex","selector":"openai-codex/fixture"}]
    if case == "worker-reviewer-fallback":
        models.append({"provider":"openai-codex","selector":"openai-codex/card-pinned"})
    if case == "worker-epic":
        models.append({"provider":"openai-codex","selector":"openai-codex/gpt-6.2-sol"})
    if case.startswith("worker-provider-"):
        models.append({"provider":"anthropic","selector":"anthropic/fixture"})
    print(json.dumps({"models": models}))
elif "config" in args and "get" in args:
    print('{"value":[]}')
elif os.environ.get("STRM_BOARD_CHILD"):
    assert case == "worker-reviewer-fallback"
    assert os.environ["STRM_BOARD_CHILD"] == args[args.index("--agent-name") + 1] == "reviewer-b"
    assert os.environ["STRM_BOARD_EXPECTED_MODEL"] == args[args.index("--model") + 1] == "openai-codex/fixture"
    task = json.loads(Path(args[args.index("-p") + 1][1:]).read_text())
    assert task["writable"] == [] and task["card"]["number"] == 42
    assert (Path(os.environ["STRM_BOARD_CHECKOUT"]) / "src/note").read_text() == "after\n"
    fd = os.open(os.environ["STRM_BOARD_CHILD_READY"], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    os.close(fd)
    frame("message_end", message={"role":"assistant", "stopReason":"stop",
                                 "content":[{"type":"text", "text":"Review: AGREE"}]})
elif (root / "fixture-omp-path").exists():
    from time import monotonic, sleep
    omp = (root / "fixture-omp-path").read_text()
    # Real extension and tool readiness, without issuing a model request.
    rpc = args[:args.index("--mode")] + ["--mode", "rpc", "--no-session"]
    rpc[rpc.index("--model") + 1] = "openai/gpt-4o-mini"
    env = dict(os.environ, OPENAI_API_KEY="fixture-not-a-credential", STRM_BOARD_PARENT_MODEL="openai/gpt-4o-mini")
    ready = Path(os.environ["STRM_BOARD_TOOL_READY"])
    with subprocess.Popen([omp, *rpc], env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as child:
        child.stdin.write(b'{"type":"get_state"}\n')
        child.stdin.flush()
        deadline = monotonic() + 10
        while not ready.exists() and child.poll() is None and monotonic() < deadline:
            sleep(0.025)
        child.terminate()
        _, diagnostics = child.communicate(timeout=2)
    if not ready.exists():
        (root / "fixture-diagnostics").write_bytes(diagnostics)
        sys.exit(15)
    receipt = json.loads(ready.read_text())
    if "mcp_safe-local_probe" not in receipt["tools"]:
        (root / "fixture-diagnostics").write_text(json.dumps(receipt))
        sys.exit(16)
    prompt = start()
    write_receipt("STRM_BOARD_FINISH", {"state":"evidence","summary":"Fixture runtime receipt","checks":[]})
    finish(prompt)
elif (root / "card-case").read_text() in ("worker-finish-terminal", "worker-checkpoint-kill"):
    source = Path(next(arg for arg in args if arg.endswith("/storm-board-tool.mjs")))
    extension = Path(os.environ["STRM_BOARD_TASK"]).with_name(source.name)
    extension.write_bytes(source.read_bytes())
    # MCP discovery is exercised separately against pinned OMP/Bun, not Node.
    extension.with_name("storm-board-mcp.mjs").write_text("export function loadBoardMcp() { throw Error('unexpected MCP'); }")
    terminal = (root / "card-case").read_text() == "worker-finish-terminal"
    ready = {**READY, "mcp":[{"name":"safe-local","state":"loaded"}]}
    fd = os.open(os.environ["STRM_BOARD_TOOL_READY"], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as file:
        json.dump(ready, file)
    prompt = start()
    result = subprocess.run(["/usr/bin/node", "--input-type=module", "-e", """
        import { strict as assert } from 'node:assert';
        import { execFileSync } from 'node:child_process';
        import { pathToFileURL } from 'node:url';
        const { default: boardTool } = await import(pathToFileURL(process.argv[1]));
        const tools = new Map();
        const schema = new Proxy({}, {get: () => () => ({})});
        boardTool({typebox: {Type: schema}, on() {}, registerTool(tool) { tools.set(tool.name, tool); }});
        const shell = command => tools.get('board_shell').execute('fixture', {command});
        const finish = report => tools.get('board_finish').execute('fixture', report);
        // A slow command stops, its work is kept, and the checkout stays usable.
        const slow = await tools.get('board_shell').execute('fixture', {seconds: 1,
          command: "printf 'draft\\\\n' > src/note; trap '' TERM; echo begun; (setsid sleep 30 &) ; sleep 30; sleep 30"});
        assert.equal(slow.isError, true);
        assert.match(slow.content[0].text, /^Stopped after 1 seconds\\nbegun/);
        assert.equal(String(execFileSync('/usr/bin/git',
          ['-C', process.env.HOME + '/origin', 'show', 'card/42:src/note'])), 'draft\\n');
        const edit = await shell("test $(cat /proc/1/comm) = bash || exit 23; printf 'after\\\\n' > src/note");
        assert.equal(edit.isError, false, edit.content[0].text);
        if (process.argv[2] === 'terminal') {
          assert.equal((await finish({state: 'question', recipient: 'project-lead', question: 'Accept?',
            summary: 'Scope decision', checks: []})).isError, true);
          assert.equal((await finish({state: 'success', summary: 'Updated fixture note', checks: [],
            decisions: ['Review: AGREE', 'Follow-up: fixture follow-up']})).isError, false);
          assert.equal((await shell("printf 'late\\\\n' > src/note")).isError, true);
          assert.equal((await finish({state: 'blocked', summary: 'Late report', checks: []})).isError, true);
        }
    """, str(extension), "terminal" if terminal else "kill"], capture_output=True)
    if result.returncode:
        (root / "worker-error").write_bytes(result.stderr[-4000:])
        sys.exit(result.returncode)
    if not terminal:
        import signal
        os.kill(os.getppid(), signal.SIGKILL)
    finish(prompt)
else:
    with (root / "worker-starts").open("a") as log:
        log.write("launch\n")
    if case == "worker-reviewer-fallback":
        review_tool("ready")
    else:
        write_receipt("STRM_BOARD_TOOL_READY", READY)
    prompt = start()
    provider = args[args.index("--model") + 1].split("/")[0]
    if case == "worker-provider-down" or case == "worker-provider-switch" and provider == "openai-codex":
        with (root / "refused").open("a") as log:
            log.write(provider + "\n")
        if case == "worker-provider-switch":
            assert args[args.index("--max-cost") + 1] == "0.666666"
            (Path(os.environ["STRM_BOARD_CHECKOUT"]) / "src/note").write_text("draft\n")
            retain()
        frame("message_end", message={"role":"assistant", "stopReason":"error", "errorMessage":"private account text",
                                      "usage": {"cost": {"total": 0.25}},
                                      "errorStatus": 429 if provider == "openai-codex" else 401})
        frame("prompt_result", id=prompt["id"], status="error", agentInvoked=True, sessionSettled=True)
        sys.stdin.read()
        sys.exit(1)
    if case == "worker-epic":
        task = json.loads(Path(os.environ["STRM_BOARD_TASK"]).read_text())["body"]
        first = "Land the first item" in task
        assert "Not a milestone" not in task
        assert ("Fail the second item" in task) != first
        assert ("Playbook reference fixture." in task) == first
        assert "Competing instructions" not in task
        assert "Broad acceptance to exclude" not in task
        assert "Earlier milestone details" not in task
        assert "Disabled nested action" not in task
        if first:
            assert ("> **Stage 2: Playbook** (from #79)\n>\n> - [ ] Land the first item\n"
                    ">   - [ ] Include the nested action\n>     Further instructions for first only.\n"
                    ">   - Replace the literal `<!--` marker.\n"
                    "> \n>   ## Skills\n>   not-a-workflow-skill\n>   ```html\n>   <!-- literal example -->\n>   ```\n") in task
            assert "Second only details" not in task
        else:
            assert "> **Stage 3: Later**\n>\n> - [ ] Fail the second item\n>   - Second only details\n" in task
            assert "Further instructions for first only." not in task
    (root / "worker-started").touch()
    if (root / "card-case").read_text() == "worker-approve":
        import time
        deadline = time.monotonic() + 10
        while not (root / "release-worker").exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert (root / "release-worker").exists()
    work = Path(os.environ["STRM_BOARD_CHECKOUT"])
    prior_note = (work / "src/note").read_text() if case == "worker-epic" else None
    if case == "worker-provider-switch":
        # The second provider starts from the first one's work, within what is left of $1.
        assert (work / "src/note").read_text() == "draft\n"
        assert args[args.index("--max-cost") + 1] == "0.277777"
    if case == "worker-epic" and first:
        assert prior_note == "before\n", prior_note
    assert not list((work / ".git").iterdir()) and not (work / "private").exists()
    overlay = json.loads(Path(args[args.index("--config") + 1]).read_text())
    assert overlay["mcp"]["allowedServers"] == [False]
    bindings = json.loads(os.environ["STRM_BOARD_OPTIONS"])["mcp"]
    expected_mcp = [False] if case == "worker-reviewer-fallback" else ["denied-remote", "safe-local"]
    assert bindings == {"allowedServers":expected_mcp,"enableProjectConfig":False}
    frame("tool_execution_start", args={"command":"fixture private tool payload"})
    subprocess.run([os.environ["STRM_BOARD_BWRAP"], "--unshare-all", "--die-with-parent",
        "--new-session", "--clearenv", "--cap-drop", "ALL", "--ro-bind", "/usr", "/usr",
        "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
        "--bind", str(work), "/work", "--chdir", "/work", "--", "/usr/bin/bash", "-ec",
        "test ! -e /home && ! git rev-parse --is-inside-work-tree && printf 'after\\n' > src/note"], check=True)
    if (root / "leave-refused-scratch").exists():
        (work / ".card96-before").write_text("scratch\n")
        for directory in (work / "src/.drafts", work / "outside"):
            directory.mkdir()
            (directory / "before").write_text("scratch\n")
    if case == "worker-focused" and (root / "next-card").exists():
        (work / "src/second").write_text("another story\n")
    if case == "worker-epic" and first:
        (work / "src/obsolete").unlink()
    if case == "worker-epic" and not first:
        if prior_note == "after\n":
            (work / "src/retry-obsolete").unlink()
        else:
            assert not (work / "src/retry-obsolete").exists()
            (work / "src/retry-obsolete").write_bytes(b"fixture\0bytes")
            (work / "src/retry-obsolete").chmod(0o700)
            (work / "src/AGENTS.md").unlink()
            (work / "src/old-dir/keep").unlink()
            (work / "src/old-dir").rmdir()
            (work / "src/old-dir").write_text("refused replacement\n")
        assert prior_note in ("after\n", "unfinished\n"), prior_note
        (work / "src/note").write_text("unfinished\n" if prior_note == "after\n" else "retried unfinished\n")
    if (root / "card-case").read_text() == "worker-mode":
        (work / "src/note").chmod(0o700)
    if case == "worker-check-tamper":
        (work / "src/check.sh").write_text('#!/bin/sh\nexit 0\n')
    if case == "worker-rebase":
        assert (work / "src/latest").read_text() == "new main\n"
    if case == "worker-revert":
        (work / "src/note").write_text("before\n")
    if case == "worker-abnormal-exit":
        sys.exit(1)
    retain()
    if case == "worker-takeover":
        operator = request("prompt")
        assert operator["streamingBehavior"] == "steer"
        assert operator["message"] == "Operator instruction for the current card: Please inspect the fixture note"
        response(operator)
        frame("prompt_result", id=prompt["id"], status="completed", agentInvoked=True, sessionSettled=False)
        prompt = operator
    decisions = {
        "worker-edited-blocked": ["Review: BLOCKER"],
        "worker-reject": ["**Review:** `bLoCkEr`"],
        "worker-missing-verdict": [],
        "worker-conflicting-verdict": ["Review: AGREE", "Review: BLOCKER"],
    }.get(case, ["Review: AGREE", "Follow-up: fixture follow-up"])
    if case == "worker-reviewer-fallback":
        decisions = json.loads(review_tool("review"))
    for path, record in {
        "STRM_BOARD_FINISH": ({"state":"partial","summary":"Fixture milestone incomplete","remaining":"Complete the fixture proof","checks":[],"decisions": decisions}
                              if case == "worker-epic" and not first and prior_note == "after\n" else
                              {"state":"success","summary":"Updated the fixture note","checks":[],"decisions": decisions}),
    }.items():
        write_receipt(path, record)
    finish(prompt)
"#;

const MCP_SERVER: &str = r#"import json, os, sys
assert not os.path.exists('/home') and not os.path.exists('/work/private')
assert os.getenv('OPENAI_API_KEY') is None
assert not os.listdir('/work/.git')
assert all(line.split(':')[0].strip() == 'lo' for line in open('/proc/net/dev').readlines()[2:])
try:
    open('/work/src/note', 'a').close()
except OSError:
    pass
else:
    raise SystemExit('MCP checkout was writable')
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    if request.get('method') == 'initialize':
        result = dict(protocolVersion=request['params']['protocolVersion'],
                      capabilities={'tools': {}}, serverInfo={'name':'fixture','version':'1'})
    elif request.get('method') == 'tools/list':
        result = {'tools': [{'name':'probe','inputSchema':{'type':'object'}}]}
    else:
        result = {}
    print(json.dumps(dict(jsonrpc='2.0', id=request['id'], result=result)), flush=True)
"#;
