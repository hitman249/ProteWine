//! Построчный diff: порт ядра GNU diff (`analyze.c` + `diffseq.h`) на Rust.
//!
//! Раньше снапшот вызывал внешний `diff --text -c`, разбирал контекстный вывод
//! регулярками в JS и для каждой вставленной строки делал `indexOf` по первому
//! файлу — на десятках тысяч строк это квадратичная работа плюс запуск процесса.
//! Здесь тот же алгоритм выполняется в Rust в одном задании:
//!
//! * строки интернируются в числовые идентификаторы, сравнение идёт по числам;
//! * строки, не имеющие пары в другом файле, сразу помечаются правкой,
//!   частые строки отбрасываются провизорно (`discard_confusing_lines`);
//! * `diag`/`compareseq` — линейный по памяти вариант Myers: встречный поиск
//!   даёт середину кратчайшего сценария правок, области делятся рекурсивно;
//! * `shift_boundaries` переносит правки между одинаковыми строками так же,
//!   как это делает GNU diff.

use std::collections::HashMap;

/// Результат сравнения: индексы строк левого и правого файлов, помеченные
/// как удалённые/вставленные. Индексы возрастают.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LineChanges {
    pub deleted: Vec<usize>,
    pub inserted: Vec<usize>,
}

/// Нижняя граница стоимости поиска, как у GNU diff без `--minimal`.
/// GNU берёт `max(4096, 2^(floor(log2(diags))/2 + 1))`; при превышении
/// `diag` делит область посередине лучших найденных путей — сценарий правок
/// остаётся корректным, но не обязательно минимальным.
const MIN_TOO_EXPENSIVE: usize = 4096;

/// Сравнить два набора строк построчно.
pub fn line_changes<'a>(left: &[&'a str], right: &[&'a str]) -> LineChanges {
    let mut identifiers: HashMap<&'a str, u32> = HashMap::new();
    let mut intern = |line: &'a str| -> u32 {
        match identifiers.get(line) {
            Some(identifier) => *identifier,
            None => {
                let identifier = identifiers.len() as u32 + 1;
                identifiers.insert(line, identifier);
                identifier
            }
        }
    };

    let left_ids: Vec<u32> = left.iter().map(|line| intern(line)).collect();
    let right_ids: Vec<u32> = right.iter().map(|line| intern(line)).collect();

    let mut deleted = vec![false; left_ids.len()];
    let mut inserted = vec![false; right_ids.len()];

    // `discard_confusing_lines`: строки без пары в другом файле — очевидные
    // правки, частые строки — «провизорно» отбрасываемые. Отброшенные строки
    // не участвуют в Myers, а `positions` возвращает исходные номера.
    let right_counts: HashMap<u32, usize> = count_ids(&right_ids);
    let left_counts: HashMap<u32, usize> = count_ids(&left_ids);

    let mut left_discards: Vec<u8> = vec![0; left_ids.len()];
    let mut right_discards: Vec<u8> = vec![0; right_ids.len()];
    mark_discardable(&left_ids, &right_counts, &mut left_discards);
    mark_discardable(&right_ids, &left_counts, &mut right_discards);
    settle_provisional_discards(&mut left_discards);
    settle_provisional_discards(&mut right_discards);

    let mut left_kept: Vec<u32> = Vec::new();
    let mut left_positions: Vec<usize> = Vec::new();
    for (index, identifier) in left_ids.iter().enumerate() {
        if left_discards[index] == 0 {
            left_kept.push(*identifier);
            left_positions.push(index);
        } else {
            deleted[index] = true;
        }
    }

    let mut right_kept: Vec<u32> = Vec::new();
    let mut right_positions: Vec<usize> = Vec::new();
    for (index, identifier) in right_ids.iter().enumerate() {
        if right_discards[index] == 0 {
            right_kept.push(*identifier);
            right_positions.push(index);
        } else {
            inserted[index] = true;
        }
    }

    // GNU считает порог по `diags = nondiscarded_lines0 + nondiscarded_lines1 + 3`.
    let too_expensive = expensive_limit(left_kept.len() + right_kept.len() + 3);

    let offset: isize = right_kept.len() as isize + 1;
    let size = left_kept.len() + right_kept.len() + 3;
    let mut forward_diagonals = vec![-1isize; size];
    let mut backward_diagonals = vec![isize::MAX; size];

    let mut context = DiffContext {
        deleted: &mut deleted,
        inserted: &mut inserted,
        left_positions: &left_positions,
        right_positions: &right_positions,
        forward_diagonals: &mut forward_diagonals,
        backward_diagonals: &mut backward_diagonals,
        offset,
        too_expensive,
    };

    // `diff --text -c` без `-d`: минимальность не требуется, эвристика
    // `too_expensive` включена. Так же передаём флаг в подзадачи.
    compareseq(&left_kept, &right_kept, 0, left_kept.len(), 0, right_kept.len(), false, &mut context);

    // GNU diff выводит результат после `shift_boundaries`: правки переносятся
    // между одинаковыми строками, чтобы соседние изменения склеивались.
    shift_boundaries(&left_ids, &mut deleted, &inserted);
    shift_boundaries(&right_ids, &mut inserted, &deleted);

    LineChanges {
        deleted: collect_indices(deleted),
        inserted: collect_indices(inserted),
    }
}

/// Пометки строк: 0 — участвует в Myers, 1 — правка без пары,
/// 2 — провизорная правка (частая строка).
fn mark_discardable(ids: &[u32], other_counts: &HashMap<u32, usize>, discards: &mut [u8]) {
    let mut many: usize = 5;
    let mut shift: usize = ids.len() / 64;
    // GNU умножает порог на приблизительный корень из числа строк.
    loop {
        shift >>= 2;
        if shift == 0 {
            break;
        }
        many *= 2;
    }

    for (index, identifier) in ids.iter().enumerate() {
        let matches = other_counts.get(identifier).copied().unwrap_or(0);
        if matches == 0 {
            discards[index] = 1;
        } else if matches > many {
            discards[index] = 2;
        }
    }
}

/// Порт второй половины `discard_confusing_lines`: провизорные пометки
/// снимаются, если строка не окружена настоящими правками.
fn settle_provisional_discards(discards: &mut [u8]) {
    let end = discards.len();
    let mut index: usize = 0;

    while index < end {
        if discards[index] == 2 {
            // Одиночная провизорная строка вне серии правок безопасна.
            discards[index] = 0;
            index += 1;
            continue;
        }
        if discards[index] == 0 {
            index += 1;
            continue;
        }

        // Найдена настоящая правка: границы серии отбрасываемых строк.
        let mut run_end = index;
        let mut provisional: usize = 0;
        while run_end < end {
            if discards[run_end] == 0 {
                break;
            }
            if discards[run_end] == 2 {
                provisional += 1;
            }
            run_end += 1;
        }

        // Провизорные пометки в конце серии снимаются, серия укорачивается.
        while run_end > index && discards[run_end - 1] == 2 {
            run_end -= 1;
            discards[run_end] = 0;
            provisional -= 1;
        }

        let length = run_end - index;

        if provisional * 4 > length {
            // Четверть серии — провизорные: снимаем все провизорные пометки.
            let mut cursor = run_end;
            while cursor > index {
                cursor -= 1;
                if discards[cursor] == 2 {
                    discards[cursor] = 0;
                }
            }
        } else {
            let mut minimum: usize = 1;
            let mut shift: usize = length >> 2;
            // MINIMUM — приблизительный корень из LENGTH/4.
            loop {
                shift >>= 2;
                if shift == 0 {
                    break;
                }
                minimum <<= 1;
            }
            minimum += 1;

            // Снять подсерии провизорных длиной не меньше MINIMUM.
            let mut position: isize = 0;
            let mut consecutive: isize = 0;
            while position < length as isize {
                let cell = index + position as usize;
                if discards[cell] != 2 {
                    consecutive = 0;
                } else {
                    consecutive += 1;
                    if minimum as isize == consecutive {
                        // Вернуться к началу подсерии и снять её целиком.
                        position -= consecutive;
                    } else if (minimum as isize) < consecutive {
                        discards[cell] = 0;
                    }
                }
                position += 1;
            }

            // С начала серии снимать провизорные, пока не встретится
            // три настоящие правки подряд или настоящая правка после 8 строк.
            let mut consecutive: usize = 0;
            for offset in 0..length {
                let cell = index + offset;
                if offset >= 8 && discards[cell] == 1 {
                    break;
                }
                if discards[cell] == 2 {
                    consecutive = 0;
                    discards[cell] = 0;
                } else if discards[cell] == 0 {
                    consecutive = 0;
                } else {
                    consecutive += 1;
                }
                if consecutive == 3 {
                    break;
                }
            }

            index += length - 1;

            // То же самое с конца серии.
            let mut consecutive: usize = 0;
            for offset in 0..length {
                let cell = index - offset;
                if offset >= 8 && discards[cell] == 1 {
                    break;
                }
                if discards[cell] == 2 {
                    consecutive = 0;
                    discards[cell] = 0;
                } else if discards[cell] == 0 {
                    consecutive = 0;
                } else {
                    consecutive += 1;
                }
                if consecutive == 3 {
                    break;
                }
            }
        }

        index += 1;
    }
}

fn count_ids(ids: &[u32]) -> HashMap<u32, usize> {
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for identifier in ids {
        *counts.entry(*identifier).or_insert(0) += 1;
    }
    counts
}

fn collect_indices(flags: Vec<bool>) -> Vec<usize> {
    flags
        .iter()
        .enumerate()
        .filter(|(_, changed)| **changed)
        .map(|(index, _)| index)
        .collect()
}

/// Порт формулы GNU diff (`analyze.c`): `max(4096, 2^(floor(log2(diags))/2 + 1))`.
fn expensive_limit(diags: usize) -> usize {
    let logarithm = floor_log2(diags);
    let limit = 1usize << ((logarithm >> 1) + 1);
    MIN_TOO_EXPENSIVE.max(limit)
}

fn floor_log2(value: usize) -> usize {
    if value == 0 {
        return 0;
    }
    (usize::BITS - 1 - value.leading_zeros()) as usize
}

/// Общее состояние рекурсивного сравнения: флаги правок, отображение
/// «виртуальных» номеров строк (без отброшенных) на реальные и диагонали.
struct DiffContext<'a> {
    deleted: &'a mut [bool],
    inserted: &'a mut [bool],
    left_positions: &'a [usize],
    right_positions: &'a [usize],
    forward_diagonals: &'a mut [isize],
    backward_diagonals: &'a mut [isize],
    offset: isize,
    too_expensive: usize,
}

/// Середина кратчайшего сценария правок для области.
struct Partition {
    xmid: usize,
    ymid: usize,
    /// Доказана ли минимальность левой половины встречным поиском.
    lo_minimal: bool,
    /// То же для правой половины.
    hi_minimal: bool,
}

fn diagonal_index(diagonal: isize, offset: isize) -> usize {
    (diagonal + offset) as usize
}

/// Порт `diag` из diffseq.h: встречный поиск по диагоналям.
fn diag(
    left: &[u32],
    right: &[u32],
    xoff: usize,
    xlim: usize,
    yoff: usize,
    ylim: usize,
    find_minimal: bool,
    context: &mut DiffContext<'_>,
) -> Partition {
    let forward = &mut *context.forward_diagonals;
    let backward = &mut *context.backward_diagonals;
    let offset = context.offset;

    let dmin = xoff as isize - ylim as isize;
    let dmax = xlim as isize - yoff as isize;
    let fmid = xoff as isize - yoff as isize;
    let bmid = xlim as isize - ylim as isize;
    let mut fmin = fmid;
    let mut fmax = fmid;
    let mut bmin = bmid;
    let mut bmax = bmid;
    // Общая диагональ обоих поисков: чётность задаёт условие встречи.
    let odd = ((fmid - bmid) & 1) != 0;

    forward[diagonal_index(fmid, offset)] = xoff as isize;
    backward[diagonal_index(bmid, offset)] = xlim as isize;

    let mut cost: usize = 1;
    loop {
        // Верхний поиск: шаг правки на каждой диагонали.
        if fmin > dmin {
            fmin -= 1;
            forward[diagonal_index(fmin - 1, offset)] = -1;
        } else {
            fmin += 1;
        }
        if fmax < dmax {
            fmax += 1;
            forward[diagonal_index(fmax + 1, offset)] = -1;
        } else {
            fmax -= 1;
        }

        let mut diagonal = fmax;
        while diagonal >= fmin {
            let low = forward[diagonal_index(diagonal - 1, offset)];
            let high = forward[diagonal_index(diagonal + 1, offset)];
            let start = if low < high { high } else { low + 1 };
            let mut x = start;
            let mut y = start - diagonal;
            while x < xlim as isize && y < ylim as isize && left[x as usize] == right[y as usize] {
                x += 1;
                y += 1;
            }
            forward[diagonal_index(diagonal, offset)] = x;
            if odd && bmin <= diagonal && diagonal <= bmax && backward[diagonal_index(diagonal, offset)] <= x {
                return Partition {
                    xmid: x as usize,
                    ymid: y as usize,
                    lo_minimal: true,
                    hi_minimal: true,
                };
            }
            diagonal -= 2;
        }

        // Нижний поиск: расширение в другую сторону.
        if bmin > dmin {
            bmin -= 1;
            backward[diagonal_index(bmin - 1, offset)] = isize::MAX;
        } else {
            bmin += 1;
        }
        if bmax < dmax {
            bmax += 1;
            backward[diagonal_index(bmax + 1, offset)] = isize::MAX;
        } else {
            bmax -= 1;
        }

        let mut diagonal = bmax;
        while diagonal >= bmin {
            let low = backward[diagonal_index(diagonal - 1, offset)];
            let high = backward[diagonal_index(diagonal + 1, offset)];
            let start = if low < high { low } else { high - 1 };
            let mut x = start;
            let mut y = start - diagonal;
            while (xoff as isize) < x && (yoff as isize) < y && left[(x - 1) as usize] == right[(y - 1) as usize] {
                x -= 1;
                y -= 1;
            }
            backward[diagonal_index(diagonal, offset)] = x;
            if !odd && fmin <= diagonal && diagonal <= fmax && x <= forward[diagonal_index(diagonal, offset)] {
                return Partition {
                    xmid: x as usize,
                    ymid: y as usize,
                    lo_minimal: true,
                    hi_minimal: true,
                };
            }
            diagonal -= 2;
        }

        // Слишком дорого: GNU diff делит область по лучшим найденным путям.
        // Результат остаётся корректным сценарием правок, но не минимальным.
        if !find_minimal && cost >= context.too_expensive {
            let mut best_forward_total: isize = -1;
            let mut best_forward_x: isize = 0;
            let mut diagonal = fmax;
            while diagonal >= fmin {
                let mut x = forward[diagonal_index(diagonal, offset)].min(xlim as isize);
                let mut y = x - diagonal;
                if (ylim as isize) < y {
                    x = ylim as isize + diagonal;
                    y = ylim as isize;
                }
                if best_forward_total < x + y {
                    best_forward_total = x + y;
                    best_forward_x = x;
                }
                diagonal -= 2;
            }

            let mut best_backward_total = isize::MAX;
            let mut best_backward_x: isize = 0;
            let mut diagonal = bmax;
            while diagonal >= bmin {
                let mut x = backward[diagonal_index(diagonal, offset)].max(xoff as isize);
                let mut y = x - diagonal;
                if y < yoff as isize {
                    x = yoff as isize + diagonal;
                    y = yoff as isize;
                }
                if x + y < best_backward_total {
                    best_backward_total = x + y;
                    best_backward_x = x;
                }
                diagonal -= 2;
            }

            let forward_remaining = (xlim as isize + ylim as isize) - best_forward_total;
            let backward_remaining = best_backward_total - (xoff as isize + yoff as isize);
            if backward_remaining < forward_remaining {
                return Partition {
                    xmid: best_forward_x as usize,
                    ymid: (best_forward_total - best_forward_x) as usize,
                    lo_minimal: true,
                    hi_minimal: false,
                };
            }
            return Partition {
                xmid: best_backward_x as usize,
                ymid: (best_backward_total - best_backward_x) as usize,
                lo_minimal: false,
                hi_minimal: true,
            };
        }

        cost += 1;
    }
}

/// Порт `compareseq`: рекурсивное деление области в точке соответствия.
fn compareseq(
    left: &[u32],
    right: &[u32],
    mut xoff: usize,
    mut xlim: usize,
    mut yoff: usize,
    mut ylim: usize,
    mut find_minimal: bool,
    context: &mut DiffContext<'_>,
) {
    loop {
        // Общая голова и общий хвост в Myers не участвуют.
        while xoff < xlim && yoff < ylim && left[xoff] == right[yoff] {
            xoff += 1;
            yoff += 1;
        }
        while xoff < xlim && yoff < ylim && left[xlim - 1] == right[ylim - 1] {
            xlim -= 1;
            ylim -= 1;
        }

        if xoff == xlim {
            for index in yoff..ylim {
                context.inserted[context.right_positions[index]] = true;
            }
            break;
        }
        if yoff == ylim {
            for index in xoff..xlim {
                context.deleted[context.left_positions[index]] = true;
            }
            break;
        }

        let partition = diag(left, right, xoff, xlim, yoff, ylim, find_minimal, context);

        let low_size = (partition.xmid + partition.ymid) - (xoff + yoff);
        let high_size = (xlim + ylim) - (partition.xmid + partition.ymid);

        if high_size < low_size {
            // Порядок правок не важен: рекурсией идёт меньшая часть.
            compareseq(
                left,
                right,
                partition.xmid,
                xlim,
                partition.ymid,
                ylim,
                partition.hi_minimal,
                context,
            );
            xlim = partition.xmid;
            ylim = partition.ymid;
            find_minimal = partition.lo_minimal;
        } else {
            compareseq(
                left,
                right,
                xoff,
                partition.xmid,
                yoff,
                partition.ymid,
                partition.lo_minimal,
                context,
            );
            xoff = partition.xmid;
            yoff = partition.ymid;
            find_minimal = partition.hi_minimal;
        }
    }
}

fn changed_at(flags: &[bool], index: isize) -> bool {
    index >= 0 && (index as usize) < flags.len() && flags[index as usize]
}

/// Порт `shift_boundaries` из analyze.c: правка может стоять на любой из
/// одинаковых строк, поэтому её сдвигают к соседней правке в другом файле.
fn shift_boundaries(equivs: &[u32], changed: &mut [bool], other_changed: &[bool]) {
    let end = equivs.len() as isize;
    let mut i: isize = 0;
    let mut j: isize = 0;

    loop {
        // Найти начало очередной группы правок и соответствующую точку
        // во втором файле.
        while i < end && !changed_at(changed, i) {
            while changed_at(other_changed, j) {
                j += 1;
            }
            j += 1;
            i += 1;
        }

        if i == end {
            break;
        }

        let mut start = i;

        // Конец группы правок.
        loop {
            i += 1;
            if !changed_at(changed, i) {
                break;
            }
        }
        while changed_at(other_changed, j) {
            j += 1;
        }

        let mut corresponding: isize;
        loop {
            let run_length = i - start;

            // Сдвинуть группу назад, пока предыдущая неизменённая строка
            // совпадает с последней изменённой.
            while start > 0 && equivs[(start - 1) as usize] == equivs[(i - 1) as usize] {
                start -= 1;
                changed[start as usize] = true;
                i -= 1;
                changed[i as usize] = false;
                while changed_at(changed, start - 1) {
                    start -= 1;
                }
                j -= 1;
                while changed_at(other_changed, j) {
                    j -= 1;
                }
            }

            corresponding = if changed_at(other_changed, j - 1) { i } else { end };

            // Сдвинуть группу вперёд, пока первая изменённая строка
            // совпадает со следующей неизменённой. Делается после сдвига
            // назад: без склейки группа остаётся максимально справа.
            while i != end && equivs[start as usize] == equivs[i as usize] {
                changed[start as usize] = false;
                start += 1;
                changed[i as usize] = true;
                i += 1;
                while changed_at(changed, i) {
                    i += 1;
                }
                j += 1;
                while changed_at(other_changed, j) {
                    corresponding = i;
                    j += 1;
                }
            }

            if run_length == i - start {
                break;
            }
        }

        // По возможности вернуть слитую группу к соответствующей группе
        // во втором файле.
        while corresponding < i {
            start -= 1;
            changed[start as usize] = true;
            i -= 1;
            changed[i as usize] = false;
            j -= 1;
            while changed_at(other_changed, j) {
                j -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Инвариант корректного сценария: сохранившиеся строки обоих файлов
    /// совпадают поэлементно.
    fn check_script(left: &[&str], right: &[&str], changes: &LineChanges) {
        let left_kept: Vec<&str> = left
            .iter()
            .enumerate()
            .filter(|(index, _)| !changes.deleted.contains(index))
            .map(|(_, line)| *line)
            .collect();
        let right_kept: Vec<&str> = right
            .iter()
            .enumerate()
            .filter(|(index, _)| !changes.inserted.contains(index))
            .map(|(_, line)| *line)
            .collect();
        assert_eq!(left_kept, right_kept, "left={left:?} right={right:?} changes={changes:?}");
    }

    fn pseudo_random(state: &mut u64) -> u64 {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *state >> 33
    }

    fn file_content(lines: &[String]) -> String {
        if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        }
    }

    /// Разбор контекстного вывода GNU diff так же, как это делал `diff.ts`:
    /// позиция строки считается по счётчику чанка, первый символ — метка,
    /// содержимое начинается со второго символа двухсимвольного префикса.
    fn parse_gnu_context(output: &str, left: &[&str], right: &[&str]) -> LineChanges {
        let mut deleted: Vec<usize> = Vec::new();
        let mut inserted: Vec<usize> = Vec::new();
        let mut position: usize = 0;
        let mut inserting = false;

        let header_position = |line: &str| -> usize {
            line.trim_matches(|character: char| "-* \t\n\r".contains(character))
                .split(',')
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
                .saturating_sub(1)
        };

        for line in output.split('\n') {
            if line.contains("***************") {
                continue;
            }
            if line.starts_with("*** ") && line.ends_with(" ****") {
                inserting = false;
                position = header_position(line);
                continue;
            }
            if line.starts_with("--- ") && line.ends_with(" ----") {
                inserting = true;
                position = header_position(line);
                continue;
            }
            if line.starts_with("*** ") || line.starts_with("--- ") {
                continue;
            }

            let prefix = line.chars().next().unwrap_or(' ');
            let content = line.get(2..).unwrap_or("");
            match prefix {
                '-' => {
                    assert_eq!(content, left[position], "deleted line at {position}");
                    deleted.push(position);
                }
                '+' => {
                    assert_eq!(content, right[position], "inserted line at {position}");
                    inserted.push(position);
                }
                '!' => {
                    if inserting {
                        assert_eq!(content, right[position], "changed line at {position}");
                        inserted.push(position);
                    } else {
                        assert_eq!(content, left[position], "changed line at {position}");
                        deleted.push(position);
                    }
                }
                // Контекстные строки "  " — общие, позиция двигается, правок нет.
                _ => {}
            }
            position += 1;
        }

        LineChanges { deleted, inserted }
    }

    fn gnu_available() -> bool {
        std::process::Command::new("diff")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    /// Сравнить наш diff с GNU на одних и тех же файлах.
    fn compare_with_gnu(
        directory: &Path,
        name: &str,
        left_lines: &[String],
        right_lines: &[String],
    ) -> (LineChanges, LineChanges) {
        let left: Vec<&str> = left_lines.iter().map(String::as_str).collect();
        let right: Vec<&str> = right_lines.iter().map(String::as_str).collect();

        let left_path = directory.join(format!("{name}-left.txt"));
        let right_path = directory.join(format!("{name}-right.txt"));
        std::fs::write(&left_path, file_content(left_lines)).unwrap();
        std::fs::write(&right_path, file_content(right_lines)).unwrap();

        let output = std::process::Command::new("diff")
            .arg("--text")
            .arg("-c")
            .arg(&left_path)
            .arg(&right_path)
            .output()
            .unwrap();
        let reference = parse_gnu_context(&String::from_utf8_lossy(&output.stdout), &left, &right);

        (line_changes(&left, &right), reference)
    }

    #[test]
    fn identical_files_have_no_changes() {
        let lines = ["[Key]", "\"value\"=\"1\"", ""];
        let changes = line_changes(&lines, &lines);
        assert_eq!(changes, LineChanges::default());
    }

    #[test]
    fn empty_left_is_all_inserted() {
        let changes = line_changes(&[], &["a", "b"]);
        assert_eq!(changes.inserted, vec![0, 1]);
        assert!(changes.deleted.is_empty());
    }

    #[test]
    fn empty_right_is_all_deleted() {
        let changes = line_changes(&["a", "b"], &[]);
        assert_eq!(changes.deleted, vec![0, 1]);
        assert!(changes.inserted.is_empty());
    }

    #[test]
    fn insert_and_delete_indices_are_exact() {
        let left = ["[A]", "\"x\"=\"1\"", "\"y\"=\"2\""];
        let right = ["[A]", "\"x\"=\"1\"", "\"z\"=\"3\"", "\"y\"=\"2\""];
        let changes = line_changes(&left, &right);
        assert_eq!(changes.inserted, vec![2]);
        assert!(changes.deleted.is_empty());
        check_script(&left, &right, &changes);
    }

    #[test]
    fn duplicate_lines_keep_valid_script() {
        let left = ["\"a\"=\"1\"", "\"a\"=\"1\"", "\"b\"=\"2\""];
        let right = ["\"a\"=\"1\"", "\"a\"=\"1\"", "\"a\"=\"1\"", "\"b\"=\"2\""];
        let changes = line_changes(&left, &right);
        assert_eq!(changes.inserted, vec![2]);
        assert!(changes.deleted.is_empty());
        check_script(&left, &right, &changes);
    }

    #[test]
    fn random_scripts_keep_valid_script() {
        let mut state: u64 = 0x5eed;
        for _ in 0..3000 {
            let left_length = (pseudo_random(&mut state) % 10) as usize;
            let right_length = (pseudo_random(&mut state) % 10) as usize;
            let left_lines: Vec<String> = (0..left_length)
                .map(|_| format!("line-{}", pseudo_random(&mut state) % 6))
                .collect();
            let right_lines: Vec<String> = (0..right_length)
                .map(|_| format!("line-{}", pseudo_random(&mut state) % 6))
                .collect();
            let left: Vec<&str> = left_lines.iter().map(String::as_str).collect();
            let right: Vec<&str> = right_lines.iter().map(String::as_str).collect();

            let changes = line_changes(&left, &right);
            check_script(&left, &right, &changes);
        }
    }

    #[test]
    fn large_reversed_diff_keeps_valid_script() {
        // Обратный порядок 5000 строк: стоимость поиска переходит порог
        // GNU (4096), поэтому `diag` уходит в эвристику половинного деления.
        // Сценарий обязан остаться корректным (не обязательно минимальным).
        let left_lines: Vec<String> = (0..5000).map(|index| format!("line-{index}")).collect();
        let right_lines: Vec<String> = left_lines.iter().rev().cloned().collect();
        let left: Vec<&str> = left_lines.iter().map(String::as_str).collect();
        let right: Vec<&str> = right_lines.iter().map(String::as_str).collect();

        let changes = line_changes(&left, &right);
        check_script(&left, &right, &changes);
    }

    #[test]
    fn matches_gnu_diff_for_large_heuristic_case() {
        if !gnu_available() {
            return;
        }

        // Обратный порядок 5000 строк: стоимость поиска переходит порог
        // GNU (4096), включается эвристика половинного деления. Проверяем не
        // только корректность, но и совпадение разметки с GNU при той же
        // формуле `too_expensive` и тех же флагах минимальности.
        let left_lines: Vec<String> = (0..5000).map(|index| format!("line-{index}")).collect();
        let right_lines: Vec<String> = left_lines.iter().rev().cloned().collect();
        let directory = std::env::temp_dir().join(format!("protewine-diff-large-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();

        let (ours, reference) = compare_with_gnu(&directory, "large", &left_lines, &right_lines);
        assert_eq!(ours, reference);

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn matches_gnu_diff_for_distinct_lines() {
        if !gnu_available() {
            return;
        }

        let mut state: u64 = 0xd1ff;
        let directory = std::env::temp_dir().join(format!("protewine-diff-distinct-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();

        for iteration in 0..200 {
            let left_length = (pseudo_random(&mut state) % 12) as usize;
            let right_length = (pseudo_random(&mut state) % 12) as usize;
            let left_lines: Vec<String> = (0..left_length)
                .map(|index| format!("left-{iteration}-{index}"))
                .collect();
            let right_lines: Vec<String> = (0..right_length)
                .map(|index| format!("right-{iteration}-{index}"))
                .collect();

            let (ours, reference) = compare_with_gnu(&directory, &format!("d{iteration}"), &left_lines, &right_lines);
            assert_eq!(ours, reference, "iteration={iteration} left={left_lines:?} right={right_lines:?}");
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn matches_gnu_diff_for_duplicate_lines() {
        if !gnu_available() {
            return;
        }

        // Повторяющиеся строки включают `discard_confusing_lines` и
        // `shift_boundaries`: разметка должна совпасть с GNU.
        let mut state: u64 = 0x1234;
        let directory = std::env::temp_dir().join(format!("protewine-diff-duplicate-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();

        for iteration in 0..500 {
            let left_length = (pseudo_random(&mut state) % 20) as usize;
            let right_length = (pseudo_random(&mut state) % 20) as usize;
            let left_lines: Vec<String> = (0..left_length)
                .map(|_| format!("v-{}", pseudo_random(&mut state) % 4))
                .collect();
            let right_lines: Vec<String> = (0..right_length)
                .map(|_| format!("v-{}", pseudo_random(&mut state) % 4))
                .collect();

            let (ours, reference) = compare_with_gnu(&directory, &format!("u{iteration}"), &left_lines, &right_lines);
            assert_eq!(ours, reference, "iteration={iteration} left={left_lines:?} right={right_lines:?}");
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }
}
