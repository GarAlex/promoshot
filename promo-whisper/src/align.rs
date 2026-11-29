//! When each heard word is said, from the decoder's cross-attention — the
//! method of `whisper/timing.py` (`find_alignment`), which faster-whisper's
//! `word_timestamps` also uses: the alignment heads' attention logits over
//! the window's real audio, softmaxed, standardised per frame across the
//! tokens, median-filtered along time (width 7), averaged over heads; a
//! dynamic time warp of the tokens against the frames; each token starts
//! where the path first reaches it, at 50 frames a second.

/// The encoder's frame rate: 20 ms a frame.
pub const FRAMES_PER_SECOND: f64 = 50.0;

/// `heads` of [tokens][frames] attention logits → [tokens][frames] of the
/// matrix the warp follows (higher where a token is said).
pub fn matrix(heads: &[Vec<Vec<f32>>], frames: usize) -> Vec<Vec<f64>> {
    let tokens = heads.first().map_or(0, Vec::len);
    let mut sum = vec![vec![0f64; frames]; tokens];
    for head in heads {
        // Softmax over the real frames only.
        let mut w: Vec<Vec<f64>> = head
            .iter()
            .map(|row| {
                let row = &row[..frames.min(row.len())];
                let max = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let e: Vec<f64> = row.iter().map(|&x| f64::from(x - max).exp()).collect();
                let total: f64 = e.iter().sum();
                e.into_iter().map(|x| x / total).collect()
            })
            .collect();
        // Standardise each frame across the tokens (population std).
        for f in 0..frames {
            let n = tokens as f64;
            let mean = w.iter().map(|r| r[f]).sum::<f64>() / n;
            let var = w.iter().map(|r| (r[f] - mean).powi(2)).sum::<f64>() / n;
            let std = var.sqrt().max(1e-12);
            for r in &mut w {
                r[f] = (r[f] - mean) / std;
            }
        }
        for (s, r) in sum.iter_mut().zip(&w) {
            let filtered = median_filter(r, 7);
            for (a, b) in s.iter_mut().zip(filtered) {
                *a += b;
            }
        }
    }
    let n = heads.len().max(1) as f64;
    for r in &mut sum {
        for x in r.iter_mut() {
            *x /= n;
        }
    }
    sum
}

/// A median over `width` (odd) neighbours, reflect-padded at the ends as
/// `F.pad(..., mode="reflect")` pads.
pub fn median_filter(x: &[f64], width: usize) -> Vec<f64> {
    let half = width / 2;
    if x.len() <= half {
        return x.to_vec();
    }
    let at = |i: isize| -> f64 {
        let n = x.len() as isize;
        let j = if i < 0 {
            -i
        } else if i >= n {
            2 * (n - 1) - i
        } else {
            i
        };
        x[j as usize]
    };
    let mut window = vec![0f64; width];
    (0..x.len() as isize)
        .map(|i| {
            for (k, slot) in window.iter_mut().enumerate() {
                *slot = at(i + k as isize - half as isize);
            }
            window.sort_by(f64::total_cmp);
            window[half]
        })
        .collect()
}

/// The warp of `cost` ([rows][columns], lower is better): for each step of
/// the path, (row, column), from (0, 0) to the last of each — as
/// `timing.py`'s `dtw_cpu`, ties broken the same way.
pub fn dtw(cost: &[Vec<f64>]) -> Vec<(usize, usize)> {
    let n = cost.len();
    let m = cost.first().map_or(0, Vec::len);
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let mut acc = vec![vec![f64::INFINITY; m + 1]; n + 1];
    let mut trace = vec![vec![0u8; m + 1]; n + 1];
    acc[0][0] = 0.0;
    for j in 1..=m {
        for i in 1..=n {
            let (c0, c1, c2) = (acc[i - 1][j - 1], acc[i - 1][j], acc[i][j - 1]);
            let (c, t) = if c0 < c1 && c0 < c2 {
                (c0, 0)
            } else if c1 < c0 && c1 < c2 {
                (c1, 1)
            } else {
                (c2, 2)
            };
            acc[i][j] = cost[i - 1][j - 1] + c;
            trace[i][j] = t;
        }
    }
    for t in trace[0].iter_mut() {
        *t = 2;
    }
    for row in trace.iter_mut() {
        row[0] = 1;
    }
    let (mut i, mut j) = (n, m);
    let mut path = Vec::new();
    while i > 0 || j > 0 {
        // timing.py records (-1, j) on the border too; nothing reads it.
        if i > 0 && j > 0 {
            path.push((i - 1, j - 1));
        }
        match trace[i][j] {
            0 => {
                i -= 1;
                j -= 1;
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    path.reverse();
    path
}

/// The time each row first appears on `path`, in seconds — [rows].
pub fn row_starts(path: &[(usize, usize)], rows: usize) -> Vec<f64> {
    let mut starts = vec![f64::NAN; rows];
    for &(i, j) in path {
        if i < rows && starts[i].is_nan() {
            starts[i] = j as f64 / FRAMES_PER_SECOND;
        }
    }
    // A row the path skipped (it cannot, but) takes the next one's start.
    for i in (0..rows).rev() {
        if starts[i].is_nan() {
            starts[i] = starts.get(i + 1).copied().unwrap_or(0.0);
        }
    }
    starts
}

/// A heard word: its text as decoded, the token rows it spans
/// (`first..end`, rows of the text tokens), and the mean probability of
/// its tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub first: usize,
    pub end: usize,
    pub probability: f64,
}

/// The text tokens' pieces of text grouped into words as `timing.py`
/// groups them for space-separated languages: a piece starting with a
/// space starts a word; pure punctuation joins the word before it.
pub fn words(pieces: &[(String, f64)]) -> Vec<Piece> {
    let mut words: Vec<Piece> = Vec::new();
    for (k, (text, p)) in pieces.iter().enumerate() {
        let bare = text.trim();
        let punctuation = !bare.is_empty() && bare.chars().all(|c| c.is_ascii_punctuation());
        let starts = text.starts_with(' ') || words.is_empty();
        match words.last_mut() {
            Some(last) if punctuation || !starts => {
                last.text.push_str(text);
                if !punctuation {
                    // A word's time runs through its last spoken piece.
                    last.end = k + 1;
                    let n = (last.end - last.first) as f64;
                    last.probability += (p - last.probability) / n;
                }
            }
            _ if bare.is_empty() => {}
            _ => words.push(Piece {
                text: text.clone(),
                first: k,
                end: k + 1,
                probability: *p,
            }),
        }
    }
    for w in &mut words {
        w.text = w.text.trim().to_string();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warp_follows_the_cheap_diagonal() {
        // Three tokens over nine frames, each cheap over its own third.
        let cost: Vec<Vec<f64>> = (0..3)
            .map(|i| {
                (0..9)
                    .map(|j| if j / 3 == i { -1.0 } else { 1.0 })
                    .collect()
            })
            .collect();
        let path = dtw(&cost);
        assert_eq!(path.first(), Some(&(0, 0)));
        assert_eq!(path.last(), Some(&(2, 8)));
        let starts = row_starts(&path, 3);
        assert_eq!(starts, vec![0.0, 3.0 / 50.0, 6.0 / 50.0]);
    }

    #[test]
    fn the_median_filter_reflects_at_the_ends() {
        let x = [5.0, 1.0, 9.0, 2.0, 7.0];
        // At 0 the window is [9, 1, 5, 1, 9] → 5.
        assert_eq!(median_filter(&x, 5), vec![5.0, 2.0, 5.0, 2.0, 7.0]);
        assert_eq!(median_filter(&[1.0, 2.0], 7), vec![1.0, 2.0]);
    }

    #[test]
    fn pieces_join_into_words() {
        let pieces: Vec<(String, f64)> = [
            " Two", " point", " six", " light", "-", "hours", ",", " out",
        ]
        .iter()
        .map(|t| (t.to_string(), 0.9))
        .collect();
        let w = words(&pieces);
        let texts: Vec<&str> = w.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, vec!["Two", "point", "six", "light-hours,", "out"]);
        // "light-hours," spans light, -, hours — the comma is not timed.
        assert_eq!((w[3].first, w[3].end), (3, 6));
    }

    #[test]
    fn the_matrix_marks_where_each_token_attends() {
        // Two heads agreeing: token i attends frames 5i–5i+4 (attention is
        // broad; a one-frame spike is what the median filter removes).
        let head: Vec<Vec<f32>> = (0..4)
            .map(|i| {
                (0..20)
                    .map(|f| if f / 5 == i { 8.0 } else { 0.0 })
                    .collect()
            })
            .collect();
        let m = matrix(&[head.clone(), head], 20);
        let cost: Vec<Vec<f64>> = m.iter().map(|r| r.iter().map(|x| -x).collect()).collect();
        let starts = row_starts(&dtw(&cost), 4);
        for (i, s) in starts.iter().enumerate() {
            assert!(
                (s * 50.0 - 5.0 * i as f64).abs() <= 1.0,
                "token {i} at frame {}",
                s * 50.0
            );
        }
    }
}
