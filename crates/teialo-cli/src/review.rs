//! `teialo proposals review`: read and decide pending proposals on one screen,
//! an intuiTUIve app.
//!
//! It only asks and shows; `decide` does the work, through the same functions as
//! `teialo proposals accept` and `reject`. Nothing is decided without a second
//! key press on a confirmation that names the proposal. Several can be accepted
//! together, but only those that were on the screen.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use anyhow::Result;
use intuituive::prelude::*;
use intuituive::{ConfirmOptions, Level};
use rich::markup::escape;

use teialo_workspace::compact;
use teialo_workspace::links::LinkKind;

use crate::ui::{self, Pending};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// With the value the person corrected it to, if they did.
    Accept(Option<String>),
    /// A link, as this kind and not the one proposed.
    AcceptAs(LinkKind),
    Reject,
}

/// Carries out a decision on the proposal, as it was shown. Gives what waits
/// now if that changed more than this one.
type Decide = Box<dyn FnMut(&Pending, Decision) -> Result<Option<Vec<Pending>>>>;

/// What the person has had in front of them as it is now and did not skip, by digest.
type Read = Rc<RefCell<BTreeSet<String>>>;

/// The review screen over `pending`.
pub fn app(pending: Vec<Pending>, decide: Decide) -> App {
    let decide = Rc::new(RefCell::new(decide));
    App::new(move || {
        let pending = signal(pending);
        let selected = signal(0usize);
        // Of the proposal shown, by digest: the text below follows it, and is
        // drawn again when accepting another changed what this one would do.
        let shown = move || pending.with(|p| p.get(selected.get()).map(|p| (p.digest.clone(), serde_json::to_string(&p.link).unwrap_or_default())));
        let read = Read::default();

        let titles = move || pending.with(|p| p.iter().map(|p| escape(&p.summary())).collect());
        let list = list(titles, selected).panel_with(move || format!("Pending proposals ({})", pending.with(Vec::len)));
        let reading = read.clone();
        let detail = keyed(shown, move |shown| {
            let digest = shown.as_ref().map(|(digest, _)| digest.clone());
            reading.borrow_mut().extend(digest.clone());
            let found = pending.with_untracked(|p| p.iter().find(|p| Some(&p.digest) == digest.as_ref()).cloned());
            match found {
                Some(p) => scroll(renderable(move || ui::proposal(&p)).auto()),
                None => label("Nothing left to review."),
            }
        })
        .panel("Proposal");

        let on = |decision: Decision| {
            let (decide, read) = (decide.clone(), read.clone());
            move |cx: &mut Ctx| ask(cx, pending, selected, decision.clone(), read.clone(), decide.clone())
        };
        let (correct, corrected) = (decide.clone(), read.clone());
        let (all, every) = (decide.clone(), read.clone());
        column([
            list.percent(35).min_size(4),
            detail.flex(1),
            label("[b]↑↓[/] choose  [b]tab[/] scroll the text  [b]a[/] accept  [b]e[/] change  [b]r[/] reject  [b]s[/] skip  [b]A[/] accept all read  [b]q[/] quit").auto(),
        ])
        .on_key("a", on(Decision::Accept(None)))
        .on_key("r", on(Decision::Reject))
        .on_key("e", move |cx| edit(cx, pending, selected, corrected.clone(), correct.clone()))
        .on_key("s", move |_| {
            if let Some((digest, _)) = shown() {
                read.borrow_mut().remove(&digest);
            }
            let last = pending.with_untracked(Vec::len).saturating_sub(1);
            selected.update(|s| *s = (*s + 1).min(last));
        })
        .on_key("A", move |cx| accept_read(cx, pending, selected, every.clone(), all.clone()))
        .on_key("q esc", |cx| cx.quit())
    })
}

/// Take a decided proposal off the list, and show the others as they are now.
/// One that would do something else now has not been read.
fn decided(pending: Signal<Vec<Pending>>, read: &RefCell<BTreeSet<String>>, digest: &str, now: Option<Vec<Pending>>) {
    if let Some(now) = &now {
        // Before the list changes: the one on the screen is drawn again, and read.
        pending.with_untracked(|before| {
            let same = |digest: &String| {
                let link = |all: &[Pending]| all.iter().find(|p| p.digest == *digest).map(|p| p.link.clone());
                link(before) == link(now)
            };
            read.borrow_mut().retain(same);
        });
    }
    pending.update(|p| match now {
        Some(now) => {
            let order: Vec<String> = p.iter().map(|p| p.digest.clone()).collect();
            *p = now;
            p.sort_by_key(|p| order.iter().position(|d| *d == p.digest));
        }
        None => p.retain(|p| p.digest != digest),
    });
}

/// Correct the proposed value in the person's editor, then ask to accept that.
fn edit(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, read: Read, decide: Rc<RefCell<Decide>>) {
    let Some(proposal) = pending.with_untracked(|p| p.get(selected.get_untracked()).cloned()) else { return };
    // What is wrong with a link is mostly its kind.
    if let Some(link) = proposal.link {
        let kinds = link.kinds.clone();
        let names = kinds.iter().map(|kind| escape(&ui::safe(&ui::link_kind(*kind, &link.from, &link.to)))).collect();
        cx.pick("How do they compare?", intuituive::Origin::Center, names, move |i, cx| ask(cx, pending, selected, Decision::AcceptAs(kinds[i]), read, decide));
        return;
    }
    let before = compact::object(&proposal.request.object);
    cx.edit_text(&before.clone(), move |edited, cx| match edited {
        Ok(text) if text.trim().is_empty() || text.trim() == before.trim() => cx.notify(Level::Info, "Not changed", "The value is as it was."),
        Ok(text) => ask(cx, pending, selected, Decision::Accept(Some(text.trim().to_string())), read, decide),
        Err(e) => cx.notify(Level::Error, "Not done", escape(&ui::safe(&format!("cannot open an editor: {e}")))),
    });
}

/// Confirm, then accept every proposal the person has read.
fn accept_read(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, read: Read, decide: Rc<RefCell<Decide>>) {
    let chosen: Vec<Pending> = pending.with_untracked(|p| {
        let read = read.borrow();
        p.iter().filter(|p| read.contains(&p.digest)).cloned().collect()
    });
    if chosen.is_empty() {
        return;
    }
    let title = format!("Accept the {} you have read?", chosen.len());
    let titles = chosen.iter().map(Pending::summary).collect();
    let options = ConfirmOptions::new().width(Size::Percent(80));
    cx.confirm_with(title, "They are written to the team's pack for you to commit.", titles, options, move |cx| {
        let (mut accepted, mut failed) = (0, None);
        for proposal in chosen {
            match (decide.borrow_mut())(&proposal, Decision::Accept(None)) {
                Ok(now) => {
                    accepted += 1;
                    decided(pending, &read, &proposal.digest, now);
                }
                Err(e) => {
                    failed.get_or_insert(format!("{}: {e:#}", proposal.title()));
                }
            }
        }
        let last = pending.with_untracked(Vec::len).saturating_sub(1);
        selected.update(|s| *s = (*s).min(last));
        if accepted > 0 {
            cx.notify(Level::Success, "Accepted", accepted.to_string());
        }
        if let Some(error) = failed {
            cx.notify(Level::Error, "Not done", escape(&ui::safe(&error)));
        }
    });
}

const WRITTEN: &str = "It is written to the team's pack for you to commit.";

/// Every term that a "same as" would join, and what speaks against it, for the confirmation.
fn all_same(link: &teialo_workspace::links::LinkReview) -> String {
    let mut said = Vec::new();
    if link.same.is_longer() {
        said.push(format!("These {} terms would all mean the same:", link.same.terms.len()));
        said.extend(link.same.ids());
    }
    said.extend(link.same.warnings.iter().map(|w| format!("Warning: {w}")));
    if said.is_empty() { WRITTEN.into() } else { escape(&ui::safe(&said.join("\n"))) }
}

/// Confirm, then decide the selected proposal.
fn ask(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, decision: Decision, read: Read, decide: Rc<RefCell<Decide>>) {
    let Some(proposal) = pending.with_untracked(|p| p.get(selected.get_untracked()).cloned()) else { return };
    let (title, body) = match &decision {
        Decision::Accept(None) => (
            "Accept this proposal?",
            match &proposal.link {
                Some(link) if link.kind == LinkKind::Same => all_same(link),
                _ => WRITTEN.to_string(),
            },
        ),
        Decision::AcceptAs(LinkKind::Same) => ("Accept it as the same?", proposal.link.as_ref().map(all_same).unwrap_or_default()),
        Decision::AcceptAs(kind) => {
            ("Accept it as this?", proposal.link.as_ref().map(|l| escape(&ui::safe(&ui::link_kind(*kind, &l.from, &l.to)))).unwrap_or_default())
        }
        Decision::Accept(Some(value)) => ("Accept it corrected?", format!("Recorded as: {}", escape(&ui::safe(value)))),
        Decision::Reject => ("Reject this proposal?", "It is not recorded.".to_string()),
    };
    cx.confirm_with(title, body, vec![proposal.title()], ConfirmOptions::new().width(Size::Fixed(60)), move |cx| {
        match (decide.borrow_mut())(&proposal, decision.clone()) {
            Ok(now) => {
                decided(pending, &read, &proposal.digest, now);
                let last = pending.with_untracked(Vec::len).saturating_sub(1);
                selected.update(|s| *s = (*s).min(last));
                let (level, done) = if decision != Decision::Reject { (Level::Success, "Accepted") } else { (Level::Info, "Rejected") };
                cx.notify(level, done, escape(&proposal.title()));
            }
            // The proposal stays: nothing was decided.
            Err(e) => cx.notify(Level::Error, "Not done", escape(&ui::safe(&format!("{e:#}")))),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(subject: &str) -> Pending {
        let request = serde_json::json!({
            "subject": subject, "predicate": "grain", "object": {"literal": "one row each"}, "rationale": "Agreed."
        });
        Pending {
            digest: format!("digest-{subject}"),
            request: serde_json::from_value(request).unwrap(),
            current: vec![],
            warnings: vec![],
            code: vec![],
            link: None,
        }
    }

    type Log = Rc<RefCell<Vec<(String, Decision)>>>;

    fn review(fail: bool) -> (Log, intuituive::Driver) {
        let log = Log::default();
        let seen = log.clone();
        let decide = move |proposal: &Pending, decision| {
            seen.borrow_mut().push((proposal.digest.clone(), decision));
            if fail { anyhow::bail!("no reviewer name") } else { Ok(None) }
        };
        (log, app(vec![pending("a"), pending("b"), pending("c")], Box::new(decide)).driver(80, 24))
    }

    fn screen(driver: &intuituive::Driver) -> String {
        driver.screen().plain().join("\n")
    }

    #[test]
    fn a_decision_needs_a_confirmation_and_moves_on() {
        let (log, mut driver) = review(false);
        driver.press("a n r esc");
        assert!(log.borrow().is_empty(), "nothing without a yes");
        driver.press("down r y");
        assert_eq!(*log.borrow(), [("digest-b".to_string(), Decision::Reject)]);
        driver.press("down a y");
        assert_eq!(log.borrow()[1], ("digest-c".to_string(), Decision::Accept(None)));
        assert!(screen(&driver).contains("Pending proposals (1)"), "{}", screen(&driver));
        // The last one left is selected, and shown.
        driver.press("a y");
        assert_eq!(log.borrow()[2].0, "digest-a");
        assert!(screen(&driver).contains("Nothing left to review."), "{}", screen(&driver));
        driver.press("a y r y");
        assert_eq!(log.borrow().len(), 3);
    }

    #[test]
    fn only_what_was_read_and_not_skipped_is_accepted_together() {
        let (log, mut driver) = review(false);
        // a is on the screen at the start, b is skipped, c is then on the screen.
        driver.press("down s");
        driver.press("A");
        let asked = screen(&driver);
        assert!(asked.contains("Accept the 2 you have read?") && asked.contains("a grain: one row each"), "{asked}");
        assert!(log.borrow().is_empty());
        driver.press("y");
        let decided: Vec<String> = log.borrow().iter().map(|(d, _)| d.clone()).collect();
        assert_eq!(decided, ["digest-a", "digest-c"]);
        assert!(screen(&driver).contains("Pending proposals (1)"));

        let (log, mut driver) = review(false);
        driver.press("A y");
        assert_eq!(log.borrow().len(), 1, "the others were never shown");
    }

    #[test]
    fn a_value_can_be_corrected_before_it_is_accepted() {
        let (log, mut driver) = review(false);
        driver.press("e");
        let handoff = driver.take_handoff().expect("the editor takes the terminal");
        let file = handoff.command.get_args().last().unwrap().to_owned();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one row each");
        std::fs::write(&file, "one row per order\n").unwrap();
        driver.handed_back(handoff, Ok(Some(0)));
        driver.settle();
        assert!(screen(&driver).contains("Recorded as: one row per order"), "{}", screen(&driver));
        driver.press("y");
        assert_eq!(*log.borrow(), [("digest-a".to_string(), Decision::Accept(Some("one row per order".into())))]);
    }

    #[test]
    fn a_decision_that_fails_keeps_the_proposal() {
        let (_, mut driver) = review(true);
        driver.press("a y");
        let screen = screen(&driver);
        assert!(screen.contains("Pending proposals (3)") && screen.contains("no reviewer name"), "{screen}");
    }

    fn term(id: &str) -> serde_json::Value {
        serde_json::json!({ "id": id, "label": id, "definition": format!("What {id} is"), "aliases": [], "glossaries": ["Finance"], "sources": ["x"], "missing": false, "instructions": false })
    }

    fn linking(joined: &[&str]) -> Pending {
        let link = serde_json::json!({
            "kind": "same", "from": term("a"), "to": term("b"), "warnings": [], "kinds": ["same", "close", "broader"],
            "same": { "terms": joined.iter().map(|id| term(id)).collect::<Vec<_>>(), "joined_by": [], "warnings": [] }
        });
        Pending { link: Some(serde_json::from_value(link).unwrap()), ..pending("a") }
    }

    #[test]
    fn a_link_shows_both_terms_and_can_be_accepted_as_another_kind() {
        let log = Log::default();
        let seen = log.clone();
        let decide = move |p: &Pending, decision| {
            seen.borrow_mut().push((p.digest.clone(), decision));
            Ok(None)
        };
        let mut driver = app(vec![linking(&["a", "b", "c"])], Box::new(decide)).driver(100, 40);
        driver.press("up");
        let shown = screen(&driver);
        assert!(shown.contains("What a is") && shown.contains("What b is") && shown.contains("3 terms would all mean the same"), "{shown}");
        driver.press("a");
        assert!(screen(&driver).contains("These 3 terms would all mean the same"), "{}", screen(&driver));
        driver.press("n e down enter y");
        assert_eq!(*log.borrow(), [("digest-a".to_string(), Decision::AcceptAs(LinkKind::Close))]);
    }

    #[test]
    fn a_link_is_drawn_again_when_another_makes_it_join_more() {
        let decide = |_: &Pending, _| Ok(Some(vec![linking(&["a", "b", "c", "d"])]));
        let mut driver = app(vec![pending("first"), linking(&["a", "b"])], Box::new(decide)).driver(100, 40);
        driver.press("a y");
        assert!(screen(&driver).contains("4 terms would all mean the same"), "{}", screen(&driver));
    }

    #[test]
    fn a_link_that_changed_since_it_was_read_is_not_accepted_with_the_read_ones() {
        let log = Log::default();
        let seen = log.clone();
        let decide = move |p: &Pending, decision| {
            seen.borrow_mut().push((p.digest.clone(), decision));
            Ok(Some(vec![linking(&["a", "b", "c", "d"]), pending("last")]))
        };
        let mut driver = app(vec![linking(&["a", "b"]), pending("first"), pending("last")], Box::new(decide)).driver(100, 40);
        // The link is read, then the next is accepted, which makes the link join more.
        driver.press("down a y A");
        let asked = screen(&driver);
        assert!(asked.contains("Accept the 1 you have read?"), "{asked}");
        driver.press("y");
        let decided: Vec<String> = log.borrow().iter().map(|(d, _)| d.clone()).collect();
        assert_eq!(decided, ["digest-first", "digest-last"]);
    }

    #[test]
    fn a_link_shows_what_speaks_against_it() {
        let mut link = linking(&["a", "b"]);
        let review = link.link.as_mut().unwrap();
        review.warnings = vec!["A person rejected it before.".into()];
        review.same.warnings = vec!["b is recorded as broader than a.".into()];
        review.kind = LinkKind::Close;
        let mut driver = app(vec![link.clone()], Box::new(|_, _| Ok(None))).driver(100, 40);
        driver.press("up");
        let shown = screen(&driver);
        assert!(shown.contains("rejected it before") && !shown.contains("broader than"), "{shown}");
        // Chosen as the same, what speaks against that is said before the yes.
        driver.press("e enter");
        assert!(screen(&driver).contains("b is recorded as broader than a."), "{}", screen(&driver));

        link.link.as_mut().unwrap().kind = LinkKind::Same;
        let mut driver = app(vec![link], Box::new(|_, _| Ok(None))).driver(100, 40);
        driver.press("up");
        assert!(screen(&driver).contains("b is recorded as broader than a."), "{}", screen(&driver));
    }
}
