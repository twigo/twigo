use serde_json::{Value as Json, json};
use twigo_extension::{HealthFault, Kind};
use twigo_ipc::RowHealth;

use crate::widget;

fn health(kind: &Kind, cells: &[(&str, Json)]) -> Result<RowHealth, HealthFault> {
    let rule = kind.health.as_ref().expect("a rule");
    rule.of(cells.iter().map(|(column, cell)| (*column, cell)))
}

#[test]
fn a_row_is_told_by_its_cells() {
    let kind = widget(
        "health: \"${cells.Ready == 'True' ? 'healthy' : cells.Replicas == null ? 'pending' : cells.Replicas > 1 ? 'failing' : 'finished'}\"",
    );
    let cases = [
        ("True", Json::Null, RowHealth::Healthy),
        ("False", Json::Null, RowHealth::Pending),
        ("False", json!(3), RowHealth::Failing),
        ("False", json!(1), RowHealth::Finished),
    ];
    for (ready, replicas, told) in cases {
        let cells = [("Ready", json!(ready)), ("Replicas", replicas)];
        assert_eq!(health(&kind, &cells), Ok(told), "{cells:?}");
    }
}

#[test]
fn of_two_columns_with_one_name_the_first_counts() {
    let kind = widget("health: \"${cells.Available == 'False' ? 'failing' : 'healthy'}\"");
    let cells = [("Available", json!("False")), ("Available", json!(3))];
    assert_eq!(health(&kind, &cells), Ok(RowHealth::Failing));
}

#[test]
fn a_rule_that_fails_says_why() {
    let cases = [
        (
            "\"${cells.Missing == 'True' ? 'healthy' : 'pending'}\"",
            "No such key: Missing",
        ),
        (
            "\"${cells.Name}\"",
            "\"a\" is not failing, pending, healthy or finished",
        ),
    ];
    for (rule, message) in cases {
        let kind = widget(&format!("health: {rule}"));
        assert_eq!(
            health(&kind, &[("Name", json!("a"))]),
            Err(HealthFault {
                message: message.to_owned(),
                spent: false
            })
        );
    }
}

#[test]
fn a_rule_that_runs_out_of_its_budget_is_spent() {
    for rule in [
        "lists.range(1000000).all(i, i >= 0)",
        "lists.range(20000).distinct().size() > 0",
    ] {
        let kind = widget(&format!("health: \"${{{rule} ? 'healthy' : 'failing'}}\""));
        assert!(health(&kind, &[]).unwrap_err().spent, "{rule}");
    }
}
