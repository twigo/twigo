use std::sync::Arc;

use twigo_extension::{Extension, Extensions};

use crate::widget_file;

fn extension(name: &str, fields: &str) -> Arc<Extension> {
    Arc::new(Extension::read(name, &widget_file(fields)).unwrap())
}

#[test]
fn the_first_by_name_that_tells_it_tells_the_health() {
    let silent = extension("a", "");
    let second = extension("c", "health: healthy");
    let first = extension("b", "health: failing");
    let set = Extensions::new([second, silent, Arc::clone(&first)]);

    let names: Vec<_> = set
        .kinds("example.com", "Widget")
        .map(|kind| &*kind.extension)
        .collect();
    assert_eq!(names, ["a", "b", "c"]);
    let told = set.health("example.com", "widgets", "v1").unwrap();
    assert!(Arc::ptr_eq(&told, first.kinds[0].health.as_ref().unwrap()));
    assert!(set.health("example.com", "widgets", "v2").is_none());
    assert!(set.health("", "widgets", "v1").is_none());
}

#[test]
fn what_a_kind_owns_is_what_each_extension_says_of_it_each_kind_once() {
    let one = extension("a", "owns:\n  - { group: apps, kind: Deployment }");
    let other = extension(
        "b",
        "owns:\n  - { group: \"\", kind: Secret }\n  - { group: apps, kind: Deployment }",
    );
    let set = Extensions::new([other, one]);

    let owns: Vec<_> = set
        .owns("example.com", "Widget")
        .unwrap()
        .into_iter()
        .map(|owned| (owned.group.as_str(), owned.kind.as_str()))
        .collect();
    assert_eq!(owns, [("apps", "Deployment"), ("", "Secret")]);
    assert!(set.owns("apps", "Deployment").is_none());
}

#[test]
fn a_kind_owns_none_where_an_extension_says_so_and_is_not_known_where_none_does() {
    let silent = extension("a", "");
    let set = Extensions::new([Arc::clone(&silent)]);
    assert!(set.owns("example.com", "Widget").is_none());
    let set = Extensions::new([silent, extension("b", "owns: []")]);
    assert_eq!(set.owns("example.com", "Widget"), Some(Vec::new()));
}

#[test]
fn sets_are_equal_while_they_hold_the_same_extensions() {
    fn shared<T: Send + Sync>(_: &T) {}
    let one = extension("a", "");
    let set = Extensions::new([Arc::clone(&one)]);
    shared(&set);
    assert_eq!(set, Extensions::new([one]));
    assert_eq!(set, set.clone());
    assert_ne!(set, Extensions::new([extension("a", "")]));
    assert_ne!(set, Extensions::default());
}
