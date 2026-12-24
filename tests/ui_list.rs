#![allow(clippy::unwrap_used)]

use rncdu::tree::{Flags, Kind, Meta, NodeId, Tree};
use rncdu::ui::list::{List, Place, SizeKind, SortKey};

fn file(disk: u64) -> Meta {
    Meta {
        disk,
        apparent: disk,
        ..Meta::new(Kind::File)
    }
}

fn tree(items: &[(&str, Meta)]) -> Tree {
    let mut tree = Tree::new(b"/root", &Meta::new(Kind::Dir)).unwrap();
    for (name, meta) in items {
        tree.add(tree.root(), name.as_bytes(), meta).unwrap();
    }
    tree
}

fn list(tree: &Tree) -> List {
    let mut list = List::new(tree.root(), SizeKind::Disk);
    list.refresh(tree);
    list.set_height(10);
    list
}

fn names(list: &List, tree: &Tree) -> Vec<String> {
    list.rows()
        .iter()
        .map(|&id| String::from_utf8(tree.item(id).name.to_vec()).unwrap())
        .collect()
}

fn selected(list: &List, tree: &Tree) -> String {
    let id = list.selected().unwrap();
    String::from_utf8(tree.item(id).name.to_vec()).unwrap()
}

fn child(tree: &Tree, name: &str) -> NodeId {
    tree.children(tree.root())
        .find(|&id| tree.item(id).name == name.as_bytes())
        .unwrap()
}

#[test]
fn sorts_by_size_with_names_breaking_ties() {
    let tree = tree(&[("b", file(1)), ("big", file(9)), ("a", file(1))]);
    let mut list = list(&tree);
    assert_eq!(names(&list, &tree), ["big", "a", "b"]);

    list.sort_by(SortKey::Size);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["a", "b", "big"], "again reverses");
}

#[test]
fn sorts_names_without_regard_to_case() {
    let tree = tree(&[("beta", file(1)), ("Alpha", file(2)), ("alpha", file(3))]);
    let mut list = list(&tree);
    list.sort_by(SortKey::Name);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["Alpha", "alpha", "beta"]);
    list.sort_by(SortKey::Name);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["beta", "alpha", "Alpha"]);
}

#[test]
fn long_names_that_start_alike_are_in_order() {
    let names_in_order = [
        "some-long-prefix",
        "some-long-prefix-A",
        "some-long-prefix-a",
        "Some-long-prefix-b",
        "some-long-prefix-C1",
        "some-long-prefix-c2",
    ];
    let items: Vec<_> = names_in_order.iter().rev().map(|n| (*n, file(1))).collect();
    let tree = tree(&items);
    assert_eq!(names(&list(&tree), &tree), names_in_order);
}

#[test]
fn sorts_by_item_count_and_time() {
    let at = |mtime| Meta { mtime, ..file(1) };
    let mut tree = tree(&[
        ("old", at(Some(-5))),
        ("unknown", at(None)),
        ("new", at(Some(100))),
        ("dir", Meta::new(Kind::Dir)),
    ]);
    let dir = child(&tree, "dir");
    tree.add(dir, b"x", &file(1)).unwrap();

    let mut list = list(&tree);
    list.sort_by(SortKey::Modified);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["new", "old", "dir", "unknown"]);
    list.sort_by(SortKey::Items);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree)[0], "dir");
}

#[test]
fn size_kind_changes_order_and_scale() {
    let sparse = Meta {
        disk: 1,
        apparent: 100,
        ..Meta::new(Kind::File)
    };
    let tree = tree(&[("sparse", sparse), ("plain", file(10))]);
    let mut list = list(&tree);
    assert_eq!(names(&list, &tree), ["plain", "sparse"]);
    assert_eq!(list.largest(), 10);
    list.toggle_size();
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["sparse", "plain"]);
    assert_eq!(list.largest(), 100);
}

#[test]
fn filter_matches_part_of_the_name() {
    let tree = tree(&[
        ("Notes.TXT", file(1)),
        ("b.txt", file(2)),
        ("ÜBER", file(3)),
    ]);
    let mut list = list(&tree);
    list.set_filter("txt");
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["b.txt", "Notes.TXT"]);
    assert_eq!((list.rows().len(), list.total()), (2, 3));
    assert_eq!(list.largest(), 3, "bars keep their scale");

    list.set_filter("über");
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["ÜBER"]);

    list.set_filter("nothing");
    list.refresh(&tree);
    assert_eq!(list.selected(), None);
    list.set_filter("");
    list.refresh(&tree);
    assert_eq!(list.rows().len(), 3);
}

#[test]
fn stays_on_the_first_row_until_the_cursor_moves() {
    let mut tree = tree(&[("a", file(5)), ("b", file(3))]);
    let mut list = list(&tree);
    assert_eq!(selected(&list, &tree), "a");

    tree.add(tree.root(), b"c", &file(9)).unwrap();
    list.refresh(&tree);
    assert_eq!(selected(&list, &tree), "c");

    list.move_by(1);
    assert_eq!(selected(&list, &tree), "a");
    tree.add(tree.root(), b"d", &file(7)).unwrap();
    list.refresh(&tree);
    assert_eq!(selected(&list, &tree), "a", "now it follows the item");
}

#[test]
fn a_moving_item_keeps_its_place_on_the_screen() {
    let many: Vec<_> = (0..50)
        .map(|n| (format!("f{n:02}"), file(100 - n)))
        .collect();
    let items: Vec<_> = many.iter().map(|(n, m)| (n.as_str(), *m)).collect();
    let mut tree = tree(&items);
    let mut list = list(&tree);
    list.move_by(20);
    list.set_height(10);
    let line = list.cursor() - list.offset();
    for n in 0..5 {
        tree.add(tree.root(), format!("new{n}").as_bytes(), &file(1000))
            .unwrap();
    }
    list.refresh(&tree);
    list.set_height(10);
    assert_eq!(selected(&list, &tree), "f20");
    assert_eq!(list.cursor() - list.offset(), line);
}

#[test]
fn movement_stops_at_the_ends() {
    let tree = tree(&[("a", file(3)), ("b", file(2)), ("c", file(1))]);
    let mut list = list(&tree);
    list.move_by(-1);
    assert_eq!(selected(&list, &tree), "a");
    list.move_by(isize::MAX);
    assert_eq!(selected(&list, &tree), "c");
    list.move_by(isize::MIN);
    assert_eq!(selected(&list, &tree), "a");
    list.move_to(1);
    assert_eq!(selected(&list, &tree), "b");
    list.move_to(99);
    assert_eq!(
        selected(&list, &tree),
        "b",
        "a click below the list is ignored"
    );
}

#[test]
fn the_cursor_stays_in_view() {
    let many: Vec<_> = (0..30)
        .map(|n| (format!("f{n:02}"), file(100 - n)))
        .collect();
    let items: Vec<_> = many.iter().map(|(n, m)| (n.as_str(), *m)).collect();
    let tree = tree(&items);
    let mut list = list(&tree);
    list.move_by(15);
    list.set_height(10);
    assert_eq!((list.offset(), list.cursor()), (6, 15));

    // A smaller window still shows it.
    list.set_height(3);
    assert_eq!((list.offset(), list.cursor()), (13, 15));

    // The wheel moves the view, and the cursor only when it would leave the view.
    list.set_height(10);
    list.scroll(-3);
    assert_eq!((list.offset(), list.cursor()), (10, 15));
    list.scroll(100);
    assert_eq!((list.offset(), list.cursor()), (20, 20));
    list.scroll(-100);
    assert_eq!((list.offset(), list.cursor()), (0, 9));
}

#[test]
fn opening_a_directory_starts_over() {
    let mut tree = tree(&[("dir", Meta::new(Kind::Dir)), ("z", file(1))]);
    let dir = child(&tree, "dir");
    tree.add(dir, b"inside", &file(1)).unwrap();
    let mut list = list(&tree);
    list.set_filter("d");
    list.open(dir, None);
    list.refresh(&tree);
    assert_eq!(names(&list, &tree), ["inside"]);
    assert_eq!(list.filter(), "");

    let place = Place {
        selected: dir,
        row: 0,
    };
    list.open(tree.root(), Some(place));
    list.refresh(&tree);
    assert_eq!(selected(&list, &tree), "dir");
}

#[test]
fn uncounted_items_are_listed() {
    let excluded = Meta {
        flags: Flags::EXCLUDED,
        ..file(50)
    };
    let tree = tree(&[("skipped", excluded), ("a", file(1))]);
    assert_eq!(names(&list(&tree), &tree), ["a", "skipped"]);
}
