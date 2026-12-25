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

use crate::ui::{self, Pending};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// With the value the person corrected it to, if they did.
    Accept(Option<String>),
    Reject,
}

/// Carries out a decision on the proposal with this digest.
type Decide = Box<dyn FnMut(&str, Decision) -> Result<()>>;

/// The review screen over `pending`.
pub fn app(pending: Vec<Pending>, decide: Decide) -> App {
    let decide = Rc::new(RefCell::new(decide));
    App::new(move || {
        let pending = signal(pending);
        let selected = signal(0usize);
        // Of the proposal shown, by digest: the text below follows it.
        let shown = move || pending.with(|p| p.get(selected.get()).map(|p| p.digest.clone()));
        // What the person has had in front of them and did not skip.
        let read = Rc::new(RefCell::new(BTreeSet::<String>::new()));

        let titles = move || pending.with(|p| p.iter().map(|p| escape(&p.summary())).collect());
        let list = list(titles, selected).panel_with(move || format!("Pending proposals ({})", pending.with(Vec::len)));
        let reading = read.clone();
        let detail = keyed(shown, move |digest| {
            reading.borrow_mut().extend(digest.clone());
            let found = pending.with_untracked(|p| p.iter().find(|p| Some(&p.digest) == digest.as_ref()).cloned());
            match found {
                Some(p) => scroll(renderable(move || ui::proposal(&p)).auto()),
                None => label("Nothing left to review."),
            }
        })
        .panel("Proposal");

        let on = |decision: Decision| {
            let decide = decide.clone();
            move |cx: &mut Ctx| ask(cx, pending, selected, decision.clone(), decide.clone())
        };
        let correct = decide.clone();
        let (all, every) = (decide.clone(), read.clone());
        column([
            list.percent(35).min_size(4),
            detail.flex(1),
            label("[b]↑↓[/] choose  [b]tab[/] scroll the text  [b]a[/] accept  [b]e[/] correct  [b]r[/] reject  [b]s[/] skip  [b]A[/] accept all read  [b]q[/] quit").auto(),
        ])
        .on_key("a", on(Decision::Accept(None)))
        .on_key("r", on(Decision::Reject))
        .on_key("e", move |cx| edit(cx, pending, selected, correct.clone()))
        .on_key("s", move |_| {
            if let Some(digest) = shown() {
                read.borrow_mut().remove(&digest);
            }
            let last = pending.with_untracked(Vec::len).saturating_sub(1);
            selected.update(|s| *s = (*s + 1).min(last));
        })
        .on_key("A", move |cx| accept_read(cx, pending, selected, &every.borrow(), all.clone()))
        .on_key("q esc", |cx| cx.quit())
    })
}

/// Correct the proposed value in the person's editor, then ask to accept that.
fn edit(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, decide: Rc<RefCell<Decide>>) {
    let Some(proposal) = pending.with_untracked(|p| p.get(selected.get_untracked()).cloned()) else { return };
    let before = compact::object(&proposal.request.object);
    cx.edit_text(&before.clone(), move |edited, cx| match edited {
        Ok(text) if text.trim().is_empty() || text.trim() == before.trim() => cx.notify(Level::Info, "Not changed", "The value is as it was."),
        Ok(text) => ask(cx, pending, selected, Decision::Accept(Some(text.trim().to_string())), decide),
        Err(e) => cx.notify(Level::Error, "Not done", escape(&ui::safe(&format!("cannot open an editor: {e}")))),
    });
}

/// Confirm, then accept every proposal the person has read.
fn accept_read(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, read: &BTreeSet<String>, decide: Rc<RefCell<Decide>>) {
    let chosen: Vec<Pending> = pending.with_untracked(|p| p.iter().filter(|p| read.contains(&p.digest)).cloned().collect());
    if chosen.is_empty() {
        return;
    }
    let title = format!("Accept the {} you have read?", chosen.len());
    let titles = chosen.iter().map(Pending::summary).collect();
    let options = ConfirmOptions::new().width(Size::Percent(80));
    cx.confirm_with(title, "They are written to the team's pack for you to commit.", titles, options, move |cx| {
        let (mut accepted, mut failed) = (0, None);
        for proposal in chosen {
            match (decide.borrow_mut())(&proposal.digest, Decision::Accept(None)) {
                Ok(()) => {
                    accepted += 1;
                    pending.update(|p| p.retain(|p| p.digest != proposal.digest));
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

/// Confirm, then decide the selected proposal.
fn ask(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, decision: Decision, decide: Rc<RefCell<Decide>>) {
    let Some(proposal) = pending.with_untracked(|p| p.get(selected.get_untracked()).cloned()) else { return };
    let (title, body) = match &decision {
        Decision::Accept(None) => ("Accept this proposal?", "It is written to the team's pack for you to commit.".to_string()),
        Decision::Accept(Some(value)) => ("Accept it corrected?", format!("Recorded as: {}", escape(&ui::safe(value)))),
        Decision::Reject => ("Reject this proposal?", "It is not recorded.".to_string()),
    };
    cx.confirm_with(title, body, vec![proposal.title()], ConfirmOptions::new().width(Size::Fixed(60)), move |cx| {
        match (decide.borrow_mut())(&proposal.digest, decision.clone()) {
            Ok(()) => {
                pending.update(|p| p.retain(|p| p.digest != proposal.digest));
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
        Pending { digest: format!("digest-{subject}"), request: serde_json::from_value(request).unwrap(), current: vec![], warnings: vec![], code: vec![] }
    }

    type Log = Rc<RefCell<Vec<(String, Decision)>>>;

    fn review(fail: bool) -> (Log, intuituive::Driver) {
        let log = Log::default();
        let seen = log.clone();
        let decide = move |digest: &str, decision| {
            seen.borrow_mut().push((digest.to_string(), decision));
            if fail { anyhow::bail!("no reviewer name") } else { Ok(()) }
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
}
