use std::{io, time::Duration};

use super::board_protocol as github;
use crate::{
    core::board::{ready_event, report, Card, Lane, Policy},
    core::board_epic::{is_epic, Epic, Milestone},
    ports::{BoardHost, BoardProgress, BoardTopic, GitHub, PickupAge, PickupHolder},
};

pub(crate) struct Board<'a> {
    pub remote: &'a dyn GitHub,
    pub context: github::Context,
    pub policy: Policy,
}

struct Item {
    number: u32,
    node: String,
    id: String,
    status: Option<String>,
}

struct Focus {
    topic: BoardTopic,
    children: std::collections::BTreeMap<u32, String>,
}

impl Focus {
    fn includes(&self, card: &Card) -> bool {
        if card.number == self.topic.number {
            return card.node == self.topic.node;
        }
        !is_epic(card) && self.children.get(&card.number) == Some(&card.node)
    }
}

#[derive(Default)]
struct Comments {
    messages: Vec<String>,
    /// The newest claim belongs to another account on the team.
    claimed_elsewhere: bool,
    retry: Option<(String, usize)>,
}

impl Comments {
    fn strikes(&self, milestone: Option<&str>) -> usize {
        let start = self.retry.as_ref().map_or(0, |(_, start)| *start);
        self.messages[start..]
            .iter()
            .filter(|body| {
                is_report(body) && body.lines().any(|line| line == "<!-- strm-strike -->")
            })
            .filter(|body| marker(body, "strm-milestone:") == milestone)
            .filter_map(|body| marker(body, "strm-run:")?.split('-').next())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }
}

pub(crate) struct Outcome {
    pub state: String,
    pub summary: String,
    pub evidence: Vec<String>,
    pub followups: Vec<String>,
    pub recipient: Option<String>,
    pub infrastructure_failure: bool,
    pub(crate) landed: Option<String>,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) enum SkipConstraint {
    Closed,
    Chat,
    Unassigned,
    Manual,
    LaneConflict,
    NotReady,
    Blocked,
    ReadyEventUnavailable,
    InvalidReadyTimestamp,
    InvalidReadyId,
    InvalidReadyEvent,
    ReadyRemoved,
    UntrustedReady,
    RetryApproval,
    FailedRuns,
    EpicJourney,
    EpicNoMilestones,
    EpicMultipleJourneys,
    EpicDuplicateMilestones,
    EpicEmptyMilestone,
    EpicComplete,
}

impl SkipConstraint {
    fn from_reason(reason: &str) -> Self {
        match reason {
            "not an open issue" => Self::Closed,
            "reserved chat card" => Self::Chat,
            "not assigned to the pickup account" => Self::Unassigned,
            "reserved for manual work" => Self::Manual,
            "card has overlapping lane labels" => Self::LaneConflict,
            "Ready label is no longer present" => Self::NotReady,
            "waiting on the owner or blocked" => Self::Blocked,
            "invalid ready-label event timestamp" => Self::InvalidReadyTimestamp,
            "invalid ready-label event id" => Self::InvalidReadyId,
            "invalid ready-label event" => Self::InvalidReadyEvent,
            "no ready-label event was recorded" => Self::ReadyEventUnavailable,
            "latest ready-label event removed readiness" => Self::ReadyRemoved,
            "ready label was not applied by a trusted team member" => Self::UntrustedReady,
            "apply a fresh Ready label after retry approval" => Self::RetryApproval,
            "two failed runs; repository owner approval required" => Self::FailedRuns,
            "Epic needs a ## Journey checklist" => Self::EpicJourney,
            "Epic Journey has no milestones" => Self::EpicNoMilestones,
            "Epic has more than one ## Journey" => Self::EpicMultipleJourneys,
            "Epic has duplicate milestones in the same stage" => Self::EpicDuplicateMilestones,
            "Epic has an empty milestone" => Self::EpicEmptyMilestone,
            "all epic milestones are checked" => Self::EpicComplete,
            _ => Self::ReadyEventUnavailable,
        }
    }

    pub(crate) fn cli_reason(self) -> &'static str {
        match self {
            Self::Closed => "not an open issue",
            Self::Chat => "reserved chat card",
            Self::Unassigned => "not assigned to the pickup account",
            Self::Manual => "reserved for manual work",
            Self::LaneConflict => "card has overlapping lane labels",
            Self::NotReady => "Ready label is no longer present",
            Self::Blocked => "waiting on the owner or blocked",
            Self::ReadyEventUnavailable => "no ready-label event was recorded",
            Self::InvalidReadyTimestamp => "invalid ready-label event timestamp",
            Self::InvalidReadyId => "invalid ready-label event id",
            Self::InvalidReadyEvent => "invalid ready-label event",
            Self::ReadyRemoved => "latest ready-label event removed readiness",
            Self::UntrustedReady => "ready label was not applied by a trusted team member",
            Self::RetryApproval => "apply a fresh Ready label after retry approval",
            Self::FailedRuns => "two failed runs; repository owner approval required",
            Self::EpicJourney => "Epic needs a ## Journey checklist",
            Self::EpicNoMilestones => "Epic Journey has no milestones",
            Self::EpicMultipleJourneys => "Epic has more than one ## Journey",
            Self::EpicDuplicateMilestones => "Epic has duplicate milestones in the same stage",
            Self::EpicEmptyMilestone => "Epic has an empty milestone",
            Self::EpicComplete => "all epic milestones are checked",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SkippedCard {
    pub number: u32,
    pub constraint: SkipConstraint,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Skips {
    pub cards: Vec<SkippedCard>,
    pub omitted: usize,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum PickupDecision {
    Paused,
    Waiting(u64),
    Busy,
    Cancelled,
    Running(u32),
    Picked {
        number: u32,
        milestone: Option<(usize, usize)>,
        skipped: Skips,
    },
    NoPick(Skips),
    Reconciled(u32),
    PreparationBlocked(u32),
    BoardChanged(u32),
    Failed,
}

impl Skips {
    fn skip(&mut self, number: u32, constraint: SkipConstraint) {
        if self.cards.len() < 3 {
            self.cards.push(SkippedCard { number, constraint });
        } else {
            self.omitted += 1;
        }
    }
}

impl Outcome {
    pub(crate) fn blocked(error: io::Error) -> Self {
        Self {
            state: "blocked".into(),
            summary: error.to_string(),
            evidence: Vec::new(),
            followups: Vec::new(),
            recipient: None,
            infrastructure_failure: false,
            landed: None,
        }
    }

    /// Not the card's fault: it goes back to Ready without counting as a failed run.
    pub(crate) fn requeued(summary: String) -> Self {
        Self {
            state: "requeued".into(),
            ..Self::blocked(io::Error::other(summary))
        }
    }

    pub(crate) fn infrastructure_blocked(error: io::Error) -> Self {
        Self {
            infrastructure_failure: true,
            ..Self::blocked(error)
        }
    }
}

/// Someone changed the story while it ran. Every check happens before a push, so
/// nothing was published and the card can run again with the new text.
#[derive(Debug)]
struct StoryEdited;

impl std::fmt::Display for StoryEdited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The story changed during the run; no further writes")
    }
}

impl std::error::Error for StoryEdited {}

fn story_edited(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|error| error.is::<StoryEdited>())
}

fn cancelled<T>(decide: impl FnOnce(PickupDecision)) -> io::Result<T> {
    decide(PickupDecision::Cancelled);
    Err(io::Error::new(
        io::ErrorKind::Interrupted,
        "Pickup cancelled before claim",
    ))
}

fn pickup_status(holder: PickupHolder) -> String {
    use std::fmt::Write as _;

    const OVERDUE: Duration = Duration::from_secs(30 * 60);
    let mut status = format!("running · board pickup (held by pid {}", holder.pid);
    if let Some(name) = holder.name {
        let _ = write!(status, ", {name}");
    }
    status.push(')');
    status.push_str(match holder.age {
        Some(PickupAge::Held(age)) if age > OVERDUE => {
            " · close the holding session to release the lock"
        }
        Some(PickupAge::Process(age)) if age > OVERDUE => {
            " · if held for over 30 minutes, close the holding session to release the lock"
        }
        _ => "",
    });
    status
}

impl Board<'_> {
    pub(crate) fn verify(&self) -> io::Result<()> {
        for lane in Lane::ALL {
            if !self
                .context
                .status_options
                .contains_key(self.policy.status(lane))
            {
                return Err(io::Error::other(format!(
                    "Missing Project Status option: {}",
                    self.policy.status(lane)
                )));
            }
        }
        if !self
            .context
            .members
            .iter()
            .any(|member| member.eq_ignore_ascii_case(&self.context.login))
        {
            return Err(io::Error::other(
                "The signed-in GitHub account is not on the board team",
            ));
        }
        Ok(())
    }

    /// Cards that automatic pickup has or will touch, with the reason for a blocked one.
    pub(crate) fn active(&self) -> io::Result<Vec<String>> {
        let mut rows = Vec::new();
        for card in self.cards()?.iter().filter(|card| !card.closed) {
            let Ok(lane @ (Lane::Ready | Lane::Running | Lane::Review | Lane::Blocked)) =
                self.policy.lane(card)
            else {
                continue;
            };
            let mut row = format!(
                "#{} · {} · {}",
                card.number,
                self.policy.status(lane),
                card.title
            );
            if lane == Lane::Blocked {
                let comments = self.comments(card)?;
                let report = comments.messages.iter().rev().find(|body| is_report(body));
                // Header, marker, state, then the summary.
                let reason = report
                    .and_then(|body| body.lines().skip(2).filter(|line| !line.is_empty()).nth(1));
                if let Some(reason) = reason {
                    row.push_str(" · ");
                    row.extend(reason.chars().take(200));
                }
            }
            rows.push(row);
        }
        Ok(rows)
    }

    pub(crate) fn adopt(&self) -> io::Result<()> {
        self.verify()?;
        if let Some(label) = &self.policy.manual_label {
            github::ensure_label(self.remote, &self.context, label)?;
        }
        Ok(())
    }

    pub(crate) fn reconcile(&self, host: &dyn BoardHost) -> io::Result<Vec<String>> {
        let _lock = host.lock()?;
        self.verify()?;
        let cards = self.cards()?;
        let items = self.items()?;
        self.reconcile_items(&cards, &items)
    }

    pub(crate) fn tick(
        &self,
        host: &dyn BoardHost,
        decide: impl FnOnce(PickupDecision),
    ) -> io::Result<String> {
        let _lock = match host.lock() {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                decide(PickupDecision::Busy);
                if let Some(holder) = host.hand_pickup_holder() {
                    return Ok(pickup_status(holder));
                }
                let cards = self.cards()?;
                if let Some(card) = self.running_card(&cards) {
                    return Ok(format!("running · #{}", card.number));
                }
                return Ok(self.running_item(&self.items()?).map_or_else(
                    || "running · board pickup".into(),
                    |item| format!("running · #{}", item.number),
                ));
            }
            Err(error) => return Err(error),
        };
        self.tick_locked(host, None, decide)
    }

    pub(crate) fn tick_locked(
        &self,
        host: &dyn BoardHost,
        focus: Option<u32>,
        decide: impl FnOnce(PickupDecision),
    ) -> io::Result<String> {
        if host.cancelled() {
            return cancelled(decide);
        }
        self.verify()?;
        let cards = self.cards()?;
        let mut items = self.items()?;
        let focus = focus
            .map(|number| self.focused_scope(&cards, number))
            .transpose()?;
        let topic = focus.as_ref().map(|focus| &focus.topic);
        if host.cancelled() {
            return cancelled(decide);
        }
        self.finish_closed(&cards, &mut items)?;
        if let Some(card) = self.running_card(&cards) {
            let repair = focus.as_ref().is_none_or(|focus| focus.includes(card));
            if repair {
                self.ensure_topic(card, topic)?;
                if host.cancelled() {
                    return cancelled(decide);
                }
            }
            decide(PickupDecision::Running(card.number));
            if repair && !self.interrupted(host, card, &items, topic)? {
                return Ok(format!(
                    "running · #{} · claimed on another machine",
                    card.number
                ));
            }
            return Ok(format!("running · #{}", card.number));
        }
        if let Some(item) = self.running_item(&items) {
            decide(PickupDecision::Running(item.number));
            return Ok(format!("running · #{}", item.number));
        }
        if let Some(minutes) = host.waiting() {
            decide(PickupDecision::Waiting(minutes));
            return Ok(format!(
                "waiting · no AI provider available · next try in {minutes} min"
            ));
        }
        let mut next = None;
        let mut skipped = Skips::default();
        for card in cards.iter().filter(|card| {
            self.has_lane(card, Lane::Ready)
                && focus.as_ref().is_none_or(|focus| focus.includes(card))
        }) {
            if let Some(reason) = self.policy.skip(card, &self.context.login) {
                skipped.skip(card.number, SkipConstraint::from_reason(&reason));
                continue;
            }
            let epic = if is_epic(card) {
                match Epic::parse(&card.body) {
                    Ok(epic) if epic.next().is_some() => Some(epic),
                    Ok(_) => {
                        skipped.skip(card.number, SkipConstraint::EpicComplete);
                        continue;
                    }
                    Err(error) => {
                        skipped.skip(card.number, SkipConstraint::from_reason(&error.to_string()));
                        continue;
                    }
                }
            } else {
                None
            };
            let event = match self.event(card.number)? {
                Ok(event) => event,
                Err(reason) => {
                    skipped.skip(card.number, SkipConstraint::from_reason(&reason));
                    continue;
                }
            };
            let comments = self.comments(card)?;
            if comments
                .retry
                .as_ref()
                .is_some_and(|(date, _)| event.0 <= *date)
            {
                skipped.skip(card.number, SkipConstraint::RetryApproval);
                continue;
            }
            let milestone = epic.as_ref().and_then(Epic::next).map(Milestone::id);
            if comments.strikes(milestone) >= 2 {
                skipped.skip(card.number, SkipConstraint::FailedRuns);
                continue;
            }
            if next
                .as_ref()
                .is_some_and(|(_, earliest, _, _)| event >= *earliest)
            {
                continue;
            }
            next = Some((card, event, comments, epic));
        }
        if let Some((card, event, comments, epic)) = next {
            let number = card.number;
            self.attempt(
                host,
                card,
                &items,
                &event,
                &comments,
                epic.as_ref(),
                topic,
                skipped,
                decide,
            )?;
            return Ok(format!("processed · #{number}"));
        }
        if host.cancelled() {
            return cancelled(decide);
        }
        let summary = skipped.cards.first().map_or_else(
            || "idle · 0 ready".into(),
            |skip| {
                format!(
                    "idle · 0 eligible · #{} skipped: {}",
                    skip.number,
                    skip.constraint.cli_reason()
                )
            },
        );
        decide(PickupDecision::NoPick(skipped));
        Ok(summary)
    }

    fn focused_scope(&self, cards: &[Card], number: u32) -> io::Result<Focus> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
        let epic = cards
            .iter()
            .find(|card| card.number == number)
            .ok_or_else(|| invalid(format!("Epic #{number} was not found in this repository")))?;
        if epic.closed {
            return Err(invalid(format!("Epic #{number} is closed")));
        }
        if !is_epic(epic) {
            return Err(invalid(format!("Issue #{number} is not labeled Epic")));
        }
        let children = github::sub_issues(self.remote, &self.context, epic.number)?;
        for (child_number, child_node) in &children {
            if let Ok(index) = cards.binary_search_by_key(child_number, |card| card.number) {
                if cards[index].node != *child_node {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "GitHub returned a mismatched sub-issue identity",
                    ));
                }
            }
        }
        Ok(Focus {
            topic: BoardTopic {
                number: epic.number,
                node: epic.node.clone(),
            },
            children,
        })
    }

    fn topic_matches(&self, card: &Card, topic: &BoardTopic) -> io::Result<bool> {
        let parent = self.fresh(topic.number)?;
        if parent.closed || !is_epic(&parent) || parent.node != topic.node {
            return Ok(false);
        }
        if topic.number == card.number {
            return Ok(!card.closed
                && is_epic(card)
                && card.node == topic.node
                && Epic::parse(&card.body).is_ok());
        }
        if card.closed || is_epic(card) {
            return Ok(false);
        }
        Ok(
            github::sub_issues(self.remote, &self.context, topic.number)?.get(&card.number)
                == Some(&card.node),
        )
    }

    fn ensure_topic(&self, card: &Card, topic: Option<&BoardTopic>) -> io::Result<()> {
        if topic.is_some_and(|topic| !self.topic_matches(card, topic).unwrap_or(false)) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Focused epic or direct sub-issue relationship changed; no further writes",
            ));
        }
        Ok(())
    }

    fn running_card<'a>(&self, cards: &'a [Card]) -> Option<&'a Card> {
        cards
            .iter()
            .find(|card| !card.closed && self.has_lane(card, Lane::Running))
    }

    fn running_item<'a>(&self, items: &'a [Item]) -> Option<&'a Item> {
        items
            .iter()
            .find(|item| item.status.as_deref() == Some(self.policy.status(Lane::Running)))
    }

    /// Closing a card ends its run: the worker stops at its next check. Without this the
    /// closed card would keep the Running status and hold up the queue.
    fn finish_closed(&self, cards: &[Card], items: &mut [Item]) -> io::Result<()> {
        let (running, done) = (
            self.policy.status(Lane::Running),
            self.policy.status(Lane::Done),
        );
        // Two separate checks, so a step that failed is repeated on the next tick.
        for card in cards.iter().filter(|card| card.closed) {
            let item = items
                .iter_mut()
                .find(|item| item.number == card.number && item.node == card.node)
                .filter(|item| item.status.as_deref() == Some(running));
            if let Some(item) = item {
                github::status(self.remote, &self.context, &item.id, done)?;
                item.status = Some(done.into());
            }
            if self.has_lane(card, Lane::Running) {
                let label = self.label(Lane::Running)?;
                github::remove_label(self.remote, &self.context, card.number, label)?;
            }
        }
        Ok(())
    }

    /// Recovers a dead local run. Returns false when another machine owns the claim:
    /// holding our lock says nothing about whether that run is still alive.
    fn interrupted(
        &self,
        host: &dyn BoardHost,
        card: &Card,
        items: &[Item],
        topic: Option<&BoardTopic>,
    ) -> io::Result<bool> {
        let comments = self.comments(card)?;
        if comments.claimed_elsewhere {
            return Ok(false);
        }
        let Some((claim, milestone)) = latest_claim(&comments.messages) else {
            return Ok(true);
        };
        // Claims from builds before 2.0.15 have no machine field.
        if claim
            .split('-')
            .nth(3)
            .is_some_and(|machine| machine == "0" || machine != host.machine().to_string())
        {
            return Ok(false);
        }
        let item = Self::item(card, items)?
            .ok_or_else(|| io::Error::other("Running card is missing its Project item"))?;
        if let Some(lane) = reported_lane(&comments.messages, claim) {
            self.ensure_topic(card, topic)?;
            self.move_card(card, &item.id, lane)?;
            host.progress(lane_progress(lane), card.number);
            return Ok(true);
        }
        let branch = format!("card/{}", card.number);
        let landing = comments.messages.iter().rev().find_map(|body| {
            let mut lines = body.strip_prefix("⚡ Storm · Publishing\n")?.lines();
            let line = lines.next()?;
            let mut fields = line
                .strip_prefix("<!-- strm-land:")?
                .strip_suffix(" -->")?
                .split(' ');
            let (run, target, landed, retained) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            (run == claim
                && crate::core::board_workflow::valid_ref(target)
                && [landed, retained]
                    .into_iter()
                    .all(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
                && fields.next().is_none())
            .then_some((target, landed, lines))
        });
        if let Some((target, landed, findings)) = landing {
            if milestone.is_some() && target != "main" {
                return Err(io::Error::other("Epic landing notice does not target main"));
            }
            let tips = host.origin_tips(&[target, &branch])?;
            if tips[0].as_deref() == Some(landed) && tips[1].is_none() {
                let outcome = Outcome {
                    state: "success".into(),
                    summary: format!(
                        "Published {landed} to {target}; confirmed after interruption"
                    ),
                    evidence: Vec::new(),
                    followups: findings
                        .filter_map(|line| line.strip_prefix("Finding: ").map(str::to_owned))
                        .collect(),
                    recipient: None,
                    infrastructure_failure: false,
                    landed: Some(landed.into()),
                };
                self.finish(
                    host,
                    card,
                    &item.id,
                    outcome,
                    (claim, milestone),
                    &comments,
                    topic,
                )?;
                return Ok(true);
            }
            // Unchanged refs cannot distinguish rejection from an in-flight push.
            return Err(io::Error::other(
                "Landing outcome is unknown; inspect private refs before changing this card",
            ));
        }
        let mut outcome = Outcome::blocked(io::Error::other(
            "Run interrupted; check origin for the last retained checkpoint",
        ));
        if host.origin_tips(&[&branch])?[0].is_some() {
            outcome.evidence.push(format!(
                "Card branch: https://github.com/{}/tree/{branch}",
                self.context.repo
            ));
        }
        self.finish(
            host,
            card,
            &item.id,
            outcome,
            (claim, milestone),
            &comments,
            topic,
        )?;
        Ok(true)
    }

    pub(crate) fn hand_start(&self, host: &dyn BoardHost, number: u32) -> io::Result<()> {
        let _lock = host.lock()?;
        self.verify()?;
        let card = self.fresh(number)?;
        if card.closed || self.policy.is_chat(number) {
            return Err(io::Error::other(
                "Only an open work card can move to Running",
            ));
        }
        if self.has_lane(&card, Lane::Running) {
            return Err(io::Error::other("This card is already Running"));
        }
        let cards = self.cards()?;
        let mut items = self.items()?;
        self.finish_closed(&cards, &mut items)?;
        if cards.iter().any(|other| {
            !other.closed && other.number != number && self.has_lane(other, Lane::Running)
        }) || items
            .iter()
            .any(|item| item.status.as_deref() == Some(self.policy.status(Lane::Running)))
        {
            return Err(io::Error::other("Another board card is Running"));
        }
        let item = self.item_id(&card, &items)?;
        github::comment(
            self.remote,
            &self.context,
            number,
            "⚡ Storm · Manual start",
        )?;
        self.move_card(&card, &item, Lane::Running)
    }

    fn attempt(
        &self,
        host: &dyn BoardHost,
        card: &Card,
        items: &[Item],
        event: &(String, u64),
        comments: &Comments,
        epic: Option<&Epic<'_>>,
        topic: Option<&BoardTopic>,
        skipped: Skips,
        decide: impl FnOnce(PickupDecision),
    ) -> io::Result<()> {
        if host.cancelled() {
            return cancelled(decide);
        }
        let run = event.1.to_string();
        if let Some(lane) = reported_lane(&comments.messages, &run) {
            let item = self.item_id(card, items)?;
            self.ensure_topic(card, topic)?;
            if host.cancelled() {
                return cancelled(decide);
            }
            decide(PickupDecision::Reconciled(card.number));
            self.move_card(card, &item, lane)?;
            host.progress(lane_progress(lane), card.number);
            return Ok(());
        }
        let milestone = epic.and_then(Epic::next);
        let mut reference_error = None;
        let projected = if let Some((epic, milestone)) = epic.zip(milestone) {
            let mut projected = card.clone();
            projected.body = epic.scoped_body(milestone);
            if let Some(number) = milestone
                .reference()
                .filter(|number| *number != card.number)
            {
                match self.fresh(number) {
                    Ok(reference) => {
                        projected
                            .body
                            .push_str(&format!("\n## Milestone reference #{number}\n"));
                        for line in reference.body.lines() {
                            projected.body.push_str("> ");
                            projected.body.push_str(line);
                            projected.body.push('\n');
                        }
                    }
                    Err(error) => {
                        reference_error = Some(io::Error::other(format!(
                            "Cannot read milestone reference #{number}: {error}"
                        )))
                    }
                }
            }
            Some(projected)
        } else {
            None
        };
        let prepared = reference_error.map_or_else(
            || host.prepare(projected.as_ref().unwrap_or(card), topic),
            Err,
        );
        if host.cancelled() {
            return cancelled(decide);
        }
        let fresh = self.fresh(card.number)?;
        let current = github::context(self.remote, &self.context.repo, &self.context.project)?;
        if let Some(topic) = topic {
            if !self.topic_matches(&fresh, topic)? {
                decide(PickupDecision::BoardChanged(card.number));
                return Ok(());
            }
        }
        if fresh != *card
            || current != self.context
            || self.event(card.number)?.as_ref() != Ok(event)
            || self
                .cards()?
                .iter()
                .any(|other| !other.closed && self.has_lane(other, Lane::Running))
            || self
                .items()?
                .iter()
                .any(|item| item.status.as_deref() == Some(self.policy.status(Lane::Running)))
        {
            decide(PickupDecision::BoardChanged(card.number));
            return Err(io::Error::other(
                "Board changed before claim; try again from a fresh tick",
            ));
        }
        let item = self.item_id(card, items)?;
        let milestone = milestone.map(Milestone::id);
        if let Err(error) = prepared {
            if host.cancelled() {
                return cancelled(decide);
            }
            decide(PickupDecision::PreparationBlocked(card.number));
            let outcome = if milestone.is_some() {
                Outcome::infrastructure_blocked(error)
            } else {
                Outcome::blocked(error)
            };
            return self.finish(
                host,
                card,
                &item,
                outcome,
                (&run, milestone),
                comments,
                topic,
            );
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let claim = format!("{run}-{}-{nonce}-{}", std::process::id(), host.machine());
        let mut claim_text = format!("⚡ Storm · Running\n<!-- strm-claim:{claim} -->");
        if let Some(milestone) = milestone {
            claim_text.push_str(&format!("\n<!-- strm-milestone:{milestone} -->"));
        }
        if let Some(topic) = topic {
            if !self.topic_matches(card, topic)? {
                decide(PickupDecision::BoardChanged(card.number));
                return Ok(());
            }
        }
        if host.cancelled() {
            return cancelled(decide);
        }
        github::comment(self.remote, &self.context, card.number, &claim_text)?;
        self.move_card(card, &item, Lane::Running)?;
        let gate = || self.confirm_claim(card, &item, &claim, topic);
        let rerun = || {
            Outcome::requeued(
                "The story changed during this run. The next run uses the new text.".into(),
            )
        };
        let give_back = |outcome| {
            let edited = self.confirm_claim(&self.fresh(card.number)?, &item, &claim, topic)?;
            self.finish(
                host,
                &edited,
                &item,
                outcome,
                (&claim, milestone),
                comments,
                topic,
            )
        };
        if let Err(error) = gate() {
            if story_edited(&error) {
                decide(PickupDecision::BoardChanged(card.number));
                return give_back(rerun());
            }
            return Err(error);
        }
        decide(PickupDecision::Picked {
            number: card.number,
            milestone: epic.and_then(Epic::progress),
            skipped,
        });
        let retention = || {
            let fresh = self.fresh(card.number)?;
            self.ensure_topic(&fresh, topic)?;
            if fresh.node != card.node
                || latest_claim(&self.comments(&fresh)?.messages).map(|(run, _)| run)
                    != Some(&claim)
            {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Board claim changed; no further writes",
                ));
            }
            Ok(())
        };
        let announce = |target: &str, landed: &str, retained: &str, findings: &[String]| {
            self.ensure_topic(card, topic)?;
            let mut notice = format!(
                "⚡ Storm · Publishing\n<!-- strm-land:{claim} {target} {landed} {retained} -->"
            );
            if let Some((epic, id)) = epic.zip(milestone) {
                let findings = normalized_findings(findings);
                let body = epic
                    .complete(id, landed, &findings)?
                    .ok_or_else(|| io::Error::other("Epic milestone already checked"))?;
                host.scan_report(&body)?;
                for finding in findings {
                    notice.push_str(&format!("\nFinding: {finding}"));
                }
                host.scan_report(&notice)?;
            }
            github::comment(self.remote, &self.context, card.number, &notice)
                .map_err(|error| io::Error::new(io::ErrorKind::Interrupted, error))
        };
        let outcome = match host.run(
            projected.as_ref().unwrap_or(card),
            milestone,
            &|| gate().map(drop),
            &retention,
            &announce,
        ) {
            Ok(result) => result,
            Err(error) if story_edited(&error) => rerun(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => Outcome::blocked(error),
        };
        let fresh = match gate() {
            // Judged against the old text, so only a published result still counts.
            Err(error) if story_edited(&error) => {
                return give_back(if outcome.landed.is_some() {
                    outcome
                } else {
                    rerun()
                });
            }
            fresh => fresh?,
        };
        self.finish(
            host,
            &fresh,
            &item,
            outcome,
            (&claim, milestone),
            comments,
            topic,
        )
    }

    fn comments(&self, card: &Card) -> io::Result<Comments> {
        // The repository identity and team have both been verified by the GitHub adapter.
        let owner = self
            .context
            .repo
            .split_once('/')
            .map(|(owner, _)| owner)
            .filter(|owner| {
                self.context
                    .members
                    .iter()
                    .any(|member| member.eq_ignore_ascii_case(owner))
            });
        let mut comments = Comments::default();
        for row in github::comments(self.remote, &self.context, card.number)? {
            let Some(login) = string(member(&row, "user").and_then(|user| member(user, "login")))
            else {
                continue;
            };
            let Some(body) = string(member(&row, "body")) else {
                continue;
            };
            if body.lines().next() == Some(RETRY_APPROVAL) {
                let approved = string(member(&row, "created_at")).filter(|date| {
                    !date.is_empty() && owner.is_some_and(|owner| login.eq_ignore_ascii_case(owner))
                });
                if let Some(date) = approved {
                    comments.retry = Some((date.to_owned(), comments.messages.len()));
                }
                continue;
            }
            let own = login.eq_ignore_ascii_case(&self.context.login);
            let member = || {
                self.context
                    .members
                    .iter()
                    .any(|member| member.eq_ignore_ascii_case(login))
            };
            if (body.starts_with("⚡ Storm · Running\n") || body == "⚡ Storm · Manual start")
                && (own || member())
            {
                comments.claimed_elsewhere = !own;
            }
            if own {
                comments.messages.push(body.to_owned());
            }
        }
        Ok(comments)
    }

    fn confirm_claim(
        &self,
        original: &Card,
        id: &str,
        claim: &str,
        topic: Option<&BoardTopic>,
    ) -> io::Result<Card> {
        let current = github::context(self.remote, &self.context.repo, &self.context.project)?;
        let card = self.fresh(original.number)?;
        let items = self.items()?;
        let item = Self::item(&card, &items)?;
        self.ensure_topic(&card, topic)?;
        let valid = current == self.context
            && !card.closed
            && card.node == original.node
            && card.assignees == original.assignees
            && self.policy.lane(&card).ok() == Some(Lane::Running)
            && original
                .labels
                .iter()
                .filter(|label| Some(label.as_str()) != self.policy.label(Lane::Ready))
                .all(|label| card.labels.contains(label))
            && card.labels.iter().all(|label| {
                original.labels.contains(label)
                    || self.policy.label(Lane::Running) == Some(label.as_str())
            })
            && item.is_some_and(|item| {
                item.id == id && item.status.as_deref() == Some(self.policy.status(Lane::Running))
            })
            && latest_claim(&self.comments(&card)?.messages).map(|(run, _)| run) == Some(claim)
            && !self.cards()?.iter().any(|other| {
                other.number != card.number && !other.closed && self.has_lane(other, Lane::Running)
            })
            && !items.iter().any(|other| {
                other.id != id && other.status.as_deref() == Some(self.policy.status(Lane::Running))
            });
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Board changed during the run; no further writes",
            ));
        }
        if card.title != original.title || card.body != original.body {
            return Err(io::Error::new(io::ErrorKind::Interrupted, StoryEdited));
        }
        Ok(card)
    }

    fn finish(
        &self,
        host: &dyn BoardHost,
        card: &Card,
        item: &str,
        mut outcome: Outcome,
        (run, milestone): (&str, Option<&str>),
        comments: &Comments,
        topic: Option<&BoardTopic>,
    ) -> io::Result<()> {
        self.ensure_topic(card, topic)?;
        let mut body_update = None;
        let (lane, strike) = if outcome.state == "requeued" {
            (Lane::Ready, false)
        } else if let Some(id) = milestone {
            if !is_epic(card) {
                outcome
                    .evidence
                    .push("The epic label was removed during this run".into());
                let landed = outcome.landed.is_some();
                (if landed { Lane::Review } else { Lane::Blocked }, false)
            } else if let Some(landed) = outcome
                .landed
                .as_ref()
                .filter(|_| outcome.state == "success")
            {
                let updated = Epic::parse(&card.body).and_then(|epic| {
                    let update =
                        epic.complete(id, landed, &normalized_findings(&outcome.followups))?;
                    let next = Epic::parse(update.as_deref().unwrap_or(&card.body))?;
                    Ok((next.next().is_some(), update))
                });
                match updated {
                    Ok((more, update)) => {
                        body_update = update;
                        (if more { Lane::Ready } else { Lane::Review }, false)
                    }
                    // Published already, so a person decides instead of retrying forever.
                    Err(error) => {
                        outcome.evidence.push(format!(
                            "Published, but not checked off in the story: {error}"
                        ));
                        (Lane::Review, false)
                    }
                }
            } else if outcome.infrastructure_failure || outcome.state == "question" {
                (Lane::Blocked, false)
            } else {
                outcome.state = "blocked".into();
                if comments.strikes(Some(id)) >= 1 {
                    outcome.evidence.push(
                        "Second failed run on this milestone; repository owner approval required before another attempt"
                            .into(),
                    );
                    (Lane::Blocked, true)
                } else {
                    outcome
                        .evidence
                        .push("The next tick will retry this milestone".into());
                    (Lane::Ready, true)
                }
            }
        } else {
            let lane = if matches!(outcome.state.as_str(), "success" | "partial" | "evidence") {
                Lane::Review
            } else {
                Lane::Blocked
            };
            let strike = lane == Lane::Blocked && !outcome.infrastructure_failure;
            if strike && comments.strikes(None) >= 1 {
                outcome.evidence.push(
                    "Second failed run; repository owner approval required before another attempt"
                        .into(),
                );
            }
            (lane, strike)
        };
        if milestone.is_some() {
            for finding in outcome.followups.drain(..) {
                outcome.evidence.push(format!("Finding: {finding}"));
            }
        }
        for finding in std::mem::take(&mut outcome.followups) {
            self.ensure_topic(card, topic)?;
            host.scan_report(&finding)?;
            match github::followup(self.remote, &self.context, card.number, &finding) {
                Ok(number) => outcome
                    .evidence
                    .push(format!("Follow-up #{number}: {finding}")),
                Err(error) => outcome
                    .evidence
                    .push(format!("Follow-up not confirmed: {finding} ({error})")),
            }
        }
        let mut text = report(
            if outcome.state == "evidence" {
                "success"
            } else {
                &outcome.state
            },
            &outcome.summary,
            &outcome.evidence,
        );
        if outcome.state == "question" {
            if let Some(recipient) = &outcome.recipient {
                text = text.replacen("❓ Storm → team", &format!("❓ Storm → {recipient}"), 1);
            }
        }
        text.push_str(&format!("\n<!-- strm-run:{run} -->"));
        if let Some(id) = milestone {
            text.push_str(&format!("\n<!-- strm-milestone:{id} -->"));
            if lane == Lane::Ready {
                text.push_str("\n<!-- strm-epic-ready -->");
            } else if lane == Lane::Blocked {
                text.push_str("\n<!-- strm-epic-blocked -->");
            }
        }
        if outcome.state == "requeued" {
            text.push_str("\n<!-- strm-requeued -->");
        }
        if outcome.infrastructure_failure {
            text.push_str("\n<!-- strm-infrastructure-blocked -->");
        }
        if strike {
            text.push_str("\n<!-- strm-strike -->");
        }
        host.scan_report(&text)?;
        if let Some(body) = body_update {
            self.ensure_topic(card, topic)?;
            host.scan_report(&body)?;
            if self.fresh(card.number)? != *card {
                return Err(io::Error::other(
                    "Epic changed before checkbox update; no further writes",
                ));
            }
            github::update_body(self.remote, &self.context, card, &body)?;
        }
        self.ensure_topic(card, topic)?;
        github::comment(self.remote, &self.context, card.number, &text)?;
        self.ensure_topic(card, topic)?;
        self.move_card(card, item, lane)?;
        let progress =
            if matches!(outcome.state.as_str(), "blocked" | "requeued") || lane == Lane::Blocked {
                BoardProgress::Blocked
            } else if lane == Lane::Review {
                BoardProgress::Review
            } else {
                BoardProgress::Landed
            };
        host.progress(progress, card.number);
        Ok(())
    }

    fn cards(&self) -> io::Result<Vec<Card>> {
        let mut cards = github::issues(self.remote, &self.context)?
            .iter()
            .filter(|value| member(value, "pull_request").is_none())
            .map(Card::parse)
            .collect::<io::Result<Vec<_>>>()?;
        cards.sort_by_key(|card| card.number);
        if cards
            .windows(2)
            .any(|pair| pair[0].number == pair[1].number)
        {
            return Err(io::Error::other("GitHub returned duplicate issues"));
        }
        Ok(cards)
    }

    fn fresh(&self, number: u32) -> io::Result<Card> {
        let value = github::issue(self.remote, &self.context, number)?;
        let card = Card::parse(&value)?;
        if card.number != number || member(&value, "pull_request").is_some() {
            return Err(io::Error::other(
                "GitHub did not return the requested issue",
            ));
        }
        Ok(card)
    }

    fn items(&self) -> io::Result<Vec<Item>> {
        github::items(self.remote, &self.context)?
            .iter()
            .filter_map(|row| {
                let content = member(row, "content")?;
                let repo = string(member(member(content, "repository")?, "nameWithOwner"))?;
                if !repo.eq_ignore_ascii_case(&self.context.repo)
                    || string(member(content, "__typename")) != Some("Issue")
                {
                    return None;
                }
                Some((|| {
                    let number = match member(content, "number") {
                        Some(crate::core::yaml::Value::Integer(value)) => value.parse::<u32>().ok(),
                        _ => None,
                    }
                    .filter(|number| *number > 0);
                    let (Some(number), Some(node), Some(id)) = (
                        number,
                        string(member(content, "id")),
                        string(member(row, "id")),
                    ) else {
                        return Err(io::Error::other(
                            "GitHub returned an incomplete Project item",
                        ));
                    };
                    let status = member(row, "status")
                        .and_then(|value| string(member(value, "name")))
                        .map(str::to_owned);
                    Ok(Item {
                        number,
                        node: node.into(),
                        id: id.into(),
                        status,
                    })
                })())
            })
            .collect()
    }

    fn item<'a>(card: &Card, items: &'a [Item]) -> io::Result<Option<&'a Item>> {
        let mut matches = items.iter().filter(|item| item.number == card.number);
        let item = matches.next();
        if item.is_some_and(|item| item.node != card.node) || matches.next().is_some() {
            return Err(io::Error::other("Project item identity is ambiguous"));
        }
        Ok(item)
    }

    fn event(&self, number: u32) -> io::Result<Result<(String, u64), String>> {
        Ok(ready_event(
            &github::events(self.remote, &self.context, number)?,
            self.label(Lane::Ready)?,
            &self.context.members,
        ))
    }

    fn item_id(&self, card: &Card, items: &[Item]) -> io::Result<String> {
        match Self::item(card, items)? {
            Some(item) => Ok(item.id.clone()),
            None => github::add_item(self.remote, &self.context, &card.node),
        }
    }

    fn reconcile_items(&self, cards: &[Card], items: &[Item]) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        let mut updates = Vec::new();
        for card in cards {
            if self.policy.is_chat(card.number) {
                continue;
            }
            let Some(item) = Self::item(card, items)? else {
                continue;
            };
            let lane = self.policy.lane(card)?;
            let status = self.policy.status(lane);
            if item.status.as_deref() != Some(status) {
                updates.push((&item.id, status, card.number));
            }
        }
        for (id, status, number) in updates {
            github::status(self.remote, &self.context, id, status)?;
            lines.push(format!("#{number}: {status}"));
        }
        Ok(lines)
    }

    fn label(&self, lane: Lane) -> io::Result<&str> {
        self.policy
            .label(lane)
            .ok_or_else(|| io::Error::other("Board lane has no configured label"))
    }

    fn has_lane(&self, card: &Card, lane: Lane) -> bool {
        self.policy.label(lane).is_some_and(|ready| {
            card.labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(ready))
        })
    }

    fn move_card(&self, card: &Card, item: &str, lane: Lane) -> io::Result<()> {
        let label = self.label(lane)?;
        if !card
            .labels
            .iter()
            .any(|old| old.eq_ignore_ascii_case(label))
        {
            github::add_label(self.remote, &self.context, card.number, label)?;
        }
        github::status(self.remote, &self.context, item, self.policy.status(lane))?;
        for old in Lane::ALL
            .into_iter()
            .filter(|old| *old != lane)
            .filter_map(|lane| self.policy.label(lane))
        {
            if card
                .labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(old))
            {
                github::remove_label(self.remote, &self.context, card.number, old)?;
            }
        }
        Ok(())
    }
}

fn lane_progress(lane: Lane) -> BoardProgress {
    match lane {
        Lane::Blocked => BoardProgress::Blocked,
        Lane::Review => BoardProgress::Review,
        _ => BoardProgress::Landed,
    }
}

fn normalized_findings(findings: &[String]) -> Vec<String> {
    findings
        .iter()
        .map(|finding| finding.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|finding| !finding.is_empty())
        .collect()
}

fn marker<'a>(body: &'a str, prefix: &str) -> Option<&'a str> {
    body.lines().find_map(|line| {
        line.strip_prefix("<!-- ")?
            .strip_prefix(prefix)?
            .strip_suffix(" -->")
    })
}

fn latest_claim(comments: &[String]) -> Option<(&str, Option<&str>)> {
    let body = comments
        .iter()
        .rev()
        .take_while(|body| body.as_str() != "⚡ Storm · Manual start")
        .find(|body| body.starts_with("⚡ Storm · Running\n"))?;
    let claim = marker(body, "strm-claim:")?;
    (!claim.is_empty() && claim.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        .then(|| (claim, marker(body, "strm-milestone:")))
}

fn is_report(body: &str) -> bool {
    body.lines().nth(1) == Some("<!-- storm-board-report -->")
}

fn reported_lane(comments: &[String], run: &str) -> Option<Lane> {
    let event = run.split('-').next()?;
    let report = comments.iter().rev().find(|body| {
        is_report(body)
            && marker(body, "strm-run:").and_then(|seen| seen.split('-').next()) == Some(event)
    })?;
    Some(
        if report.lines().any(|line| {
            line == "<!-- strm-requeued -->"
                || line == "<!-- strm-epic-ready -->" && marker(report, "strm-milestone:").is_some()
        }) {
            Lane::Ready
        } else if report.lines().any(|line| {
            matches!(
                line,
                "<!-- strm-strike -->"
                    | "<!-- strm-infrastructure-blocked -->"
                    | "<!-- strm-epic-blocked -->"
            )
        }) {
            Lane::Blocked
        } else {
            Lane::Review
        },
    )
}

const RETRY_APPROVAL: &str = "Approve retry";

use crate::core::yaml::Value;

fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    if let Value::Mapping(map) = value {
        map.get(key)
    } else {
        None
    }
}

fn string(value: Option<&Value>) -> Option<&str> {
    if let Some(Value::String(value)) = value {
        Some(value)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{pickup_status, Duration, PickupAge, PickupHolder};

    #[test]
    fn pickup_release_hint_changes_only_after_thirty_minutes() {
        let status = |age| {
            pickup_status(PickupHolder {
                pid: 123,
                name: Some("omp".into()),
                age: Some(age),
            })
        };
        let pickup = "running · board pickup (held by pid 123, omp)";
        let threshold = Duration::from_secs(1800);
        assert_eq!(
            status(PickupAge::Held(threshold - Duration::from_nanos(1))),
            pickup
        );
        assert_eq!(status(PickupAge::Held(threshold)), pickup);
        let overdue = threshold + Duration::from_nanos(1);
        assert_eq!(
            status(PickupAge::Held(overdue)),
            format!("{pickup} · close the holding session to release the lock")
        );
        assert_eq!(status(PickupAge::Process(overdue)), format!("{pickup} · if held for over 30 minutes, close the holding session to release the lock"));
    }
}
