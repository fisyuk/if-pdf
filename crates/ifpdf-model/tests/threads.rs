//! A2: детерминизм под потоками — `page(n)` и все ленивые вызовы всех страниц в 4
//! потоках против последовательного обхода: результаты и предупреждения равны.
mod common;

use common::cases::cases;
use common::{describe, open};

fn sequential(document: &ifpdf_model::Document) -> Vec<String> {
    (1..=document.page_count())
        .map(|number| describe(document, number))
        .collect()
}

fn threaded(document: &ifpdf_model::Document) -> Vec<String> {
    let count = document.page_count();
    let mut out = vec![String::new(); count];
    std::thread::scope(|scope| {
        let handles = (0..4)
            .map(|worker| {
                scope.spawn(move || {
                    // Каждый поток идёт по своим страницам в обратном порядке.
                    (1..=count)
                        .rev()
                        .filter(|number| number % 4 == worker)
                        .map(|number| (number, describe(document, number)))
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            for (number, text) in handle.join().unwrap() {
                out[number - 1] = text;
            }
        }
    });
    out
}

#[test]
fn four_threads_give_the_same_results_and_warnings_as_one() {
    let mut checked = 0;
    for case in cases() {
        let Ok(first) = open(&case.bytes) else {
            continue;
        };
        let expected = sequential(&first);
        // Новый документ: кеш заполняют четыре потока сразу.
        let fresh = open(&case.bytes).unwrap();
        assert_eq!(threaded(&fresh), expected, "{}", case.name);
        // Тот же документ после последовательного обхода.
        assert_eq!(threaded(&first), expected, "{}", case.name);
        assert_eq!(first.warnings(), fresh.warnings(), "{}", case.name);
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}
