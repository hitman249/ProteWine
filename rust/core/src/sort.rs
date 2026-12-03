//! Natural sort: числа сравниваются как числа, текст без учёта регистра.
//! Заменяет Intl.Collator из Node, которого нет в QuickJS.

use std::cmp::Ordering;

pub fn natural_compare(a: &str, b: &str) -> Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();

    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(left_char), Some(right_char)) => {
                if left_char.is_ascii_digit() && right_char.is_ascii_digit() {
                    let left_number = take_digits(&mut left);
                    let right_number = take_digits(&mut right);
                    // Ведущие нули не важны для значения, но стабильны при равенстве.
                    let left_trimmed = left_number.trim_start_matches('0');
                    let right_trimmed = right_number.trim_start_matches('0');
                    if left_trimmed.len() != right_trimmed.len() {
                        return left_trimmed.len().cmp(&right_trimmed.len());
                    }
                    match left_trimmed.cmp(right_trimmed) {
                        Ordering::Equal => {}
                        other => return other,
                    }
                    continue;
                }
                let lowered_left = left_char.to_lowercase().to_string();
                let lowered_right = right_char.to_lowercase().to_string();
                match lowered_left.cmp(&lowered_right) {
                    Ordering::Equal => {
                        left.next();
                        right.next();
                    }
                    other => return other,
                }
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(ch) = chars.peek().copied() {
        if !ch.is_ascii_digit() {
            break;
        }
        out.push(ch);
        chars.next();
    }
    out
}
