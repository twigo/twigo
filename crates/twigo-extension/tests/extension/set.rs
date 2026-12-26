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
