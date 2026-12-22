//! `teialo proposals review`: read and decide pending proposals on one screen,
//! an intuiTUIve app.
//!
//! It only asks and shows; `decide` does the work, through the same functions as
//! `teialo proposals accept` and `reject`. Nothing is decided without a second
//! key press on a confirmation that names the proposal.

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Result;
use intuituive::prelude::*;
use intuituive::{ConfirmOptions, Level};
use rich::markup::escape;

use crate::ui::{self, Pending};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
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

        let titles = move || pending.with(|p| p.iter().map(|p| escape(&p.title())).collect());
        let list = list(titles, selected).panel_with(move || format!("Pending proposals ({})", pending.with(Vec::len)));
        let detail = keyed(shown, move |digest| {
            let found = pending.with_untracked(|p| p.iter().find(|p| Some(&p.digest) == digest.as_ref()).cloned());
            match found {
                Some(p) => scroll(renderable(move || ui::proposal(&p)).auto()),
                None => label("Nothing left to review."),
            }
        })
        .panel("Proposal");

        let on = |decision| {
            let decide = decide.clone();
            move |cx: &mut Ctx| ask(cx, pending, selected, decision, decide.clone())
        };
        column([
            list.percent(35).min_size(4),
            detail.flex(1),
            label("[b]↑↓[/] choose  [b]tab[/] scroll the text  [b]a[/] accept  [b]r[/] reject  [b]q[/] quit").auto(),
        ])
        .on_key("a", on(Decision::Accept))
        .on_key("r", on(Decision::Reject))
        .on_key("q esc", |cx| cx.quit())
    })
}

/// Confirm, then decide the selected proposal.
fn ask(cx: &mut Ctx, pending: Signal<Vec<Pending>>, selected: Signal<usize>, decision: Decision, decide: Rc<RefCell<Decide>>) {
    let Some(proposal) = pending.with_untracked(|p| p.get(selected.get_untracked()).cloned()) else { return };
    let (title, body) = match decision {
        Decision::Accept => ("Accept this proposal?", "It is written to the team's pack for you to commit."),
        Decision::Reject => ("Reject this proposal?", "It is not recorded."),
    };
    cx.confirm_with(title, body, vec![proposal.title()], ConfirmOptions::new().width(Size::Fixed(60)), move |cx| {
        match (decide.borrow_mut())(&proposal.digest, decision) {
            Ok(()) => {
                pending.update(|p| p.retain(|p| p.digest != proposal.digest));
                let last = pending.with_untracked(Vec::len).saturating_sub(1);
                selected.update(|s| *s = (*s).min(last));
                let (level, done) = if decision == Decision::Accept { (Level::Success, "Accepted") } else { (Level::Info, "Rejected") };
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
        Pending { digest: format!("digest-{subject}"), request: serde_json::from_value(request).unwrap(), current: vec![], warnings: vec![] }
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
        assert_eq!(log.borrow()[1], ("digest-c".to_string(), Decision::Accept));
        assert!(screen(&driver).contains("Pending proposals (1)"), "{}", screen(&driver));
        // The last one left is selected, and shown.
        driver.press("a y");
        assert_eq!(log.borrow()[2].0, "digest-a");
        assert!(screen(&driver).contains("Nothing left to review."), "{}", screen(&driver));
        driver.press("a y r y");
        assert_eq!(log.borrow().len(), 3);
    }

    #[test]
    fn a_decision_that_fails_keeps_the_proposal() {
        let (_, mut driver) = review(true);
        driver.press("a y");
        let screen = screen(&driver);
        assert!(screen.contains("Pending proposals (3)") && screen.contains("no reviewer name"), "{screen}");
    }
}
