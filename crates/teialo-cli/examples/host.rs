//! A host program with Teialo inside it: an app that knows what its own
//! records mean, and asks the graph before it answers a person.
//!
//! ```sh
//! cargo run -p teialo --no-default-features --example host
//! ```

use teialo::{Authority, Claim, ContextRequest, DigestOptions, EntityRequest, Graph, GraphError, Layer, SearchRequest, SourceRole, vocab};
use teialo::{FixedSource, Grants, SyncOutcome};

fn main() -> Result<(), GraphError> {
    // What the workspace's admins wrote down: reviewed by people.
    let rules = [
        Claim::relation("concept:account", vocab::TYPE, "BusinessConcept"),
        Claim::literal("concept:account", vocab::LABEL, "Account"),
        Claim::literal("concept:account", vocab::ALIAS, "customer"),
        Claim::literal("concept:account", vocab::ALIAS, "client"),
        Claim::literal("concept:account", vocab::DEFINITION, "A company we sell to. A lead becomes an account at its first signed order."),
        Claim::relation("concept:contact", vocab::TYPE, "BusinessConcept"),
        Claim::literal("concept:contact", vocab::LABEL, "Contact"),
        Claim::literal("concept:contact", vocab::DEFINITION, "A person at an account. One contact per account is the billing contact."),
        Claim::relation("concept:contact", "works_at", "concept:account"),
        // Only for members who may read the credit limit field.
        for_scope("field:account.credit_limit", Claim::literal("concept:account", "credit_rule", "Credit above 50,000 needs the CFO's sign-off.")),
        // A whole object only the finance team sees, and what leads to it.
        Claim::literal("concept:write_off", vocab::SCOPE, "object:write_off"),
        Claim::literal("concept:write_off", vocab::LABEL, "Write-off"),
        Claim::literal("concept:write_off", vocab::DEFINITION, "A debt we no longer expect an account to pay."),
        Claim::relation("concept:account", "may_have", "concept:write_off"),
    ];
    // What the app reads from its own schema: structure, which the app
    // already shows, so answers leave it out unless asked.
    let schema = [Claim::literal("concept:account", "key", "account_id"), Claim::literal("concept:account", "tiers", "gold, silver, bronze")];

    let graph = Graph::builder()
        .claims("rules", Layer::Repository, Authority::Reviewed, rules)
        .source_as(SourceRole::Structure, FixedSource::new("schema", Layer::Repository, Authority::Observed, schema))
        .priority(["rules", "schema"])
        .build()?;
    for report in graph.sync(&Default::default())? {
        match report.outcome {
            SyncOutcome::Synced { records, .. } => println!("synced {} ({records} records)", report.source_id),
            SyncOutcome::Failed { error, code } => println!("{} failed [{code}]: {error}", report.source_id),
        }
    }

    // A person says "client": which of the app's things do they mean?
    println!("\nsearch \"client\"");
    for hit in graph.search(SearchRequest { query: "client".into(), ..Default::default() })?.hits {
        println!("  {} {}", hit.id, hit.summary.unwrap_or_default());
    }

    // Everything about it and what it is related to, in one answer.
    println!("\ncontext for concept:account");
    let context = graph.context(ContextRequest { ids: vec!["concept:account".into()], ..Default::default() })?;
    for entity in &context.entities {
        println!("  {}", entity.id);
        for fact in &entity.facts {
            println!("    {fact}");
        }
    }
    for relationship in &context.relationships {
        println!("  {relationship}");
    }
    println!("  left out: {}", context.omitted.unwrap_or_default());

    // The structure too, when the host asks for all of it.
    let all = graph.entity(EntityRequest { id: "concept:account".into(), include: Some(teialo::Include::All), ..Default::default() })?;
    println!("\nconcept:account, every fact");
    for fact in &all.facts {
        println!("  {fact}");
    }

    // An id nobody recorded is an answer, not an error.
    let missing = graph.entity(EntityRequest { id: "concept:acount".into(), ..Default::default() })?;
    println!("\nconcept:acount found: {}; did you mean {}?", missing.found, missing.suggestions.join(", "));

    // One member's assistant is told only what that member may see. The
    // host says what the member holds; every question then leaves the rest out.
    let entity = |graph: &Graph, id: &str| graph.entity(EntityRequest { id: id.into(), ..Default::default() });
    for (who, grants) in
        [("a sales member", Grants::new(["field:account.name"])), ("a finance member", Grants::new(["field:account.credit_limit", "object:write_off"]))]
    {
        let member = graph.for_reader(grants);
        println!("\nconcept:account for {who} ({} facts withheld)", member.withheld()?);
        for fact in entity(&member, "concept:account")?.facts {
            println!("  {fact}");
        }
        println!("  concept:write_off found: {}", entity(&member, "concept:write_off")?.found);
    }

    // The whole of it as Markdown, to put in front of a model: here, for a
    // member who holds no scope.
    println!("\ndigest\n{}", graph.for_reader(Grants::default()).digest(&DigestOptions::default())?);
    Ok(())
}

/// `claim`, for readers who hold `scope`.
fn for_scope(scope: &str, mut claim: Claim) -> Claim {
    claim.qualifiers.insert(vocab::SCOPE.into(), scope.into());
    claim
}
