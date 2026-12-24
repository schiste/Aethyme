//! Scores and levels.

pub(super) fn ratio_scaled(numerator: usize, denominator: usize, scale: i32) -> i32 {
    if denominator == 0 {
        return 0;
    }
    ((numerator as f32 / denominator as f32) * scale as f32).round() as i32
}

pub(super) fn clamp_score(score: i32) -> u16 {
    score.clamp(0, 100) as u16
}

pub(super) fn signal_level(score: u16) -> &'static str {
    match score {
        80..=100 => "strong",
        55..=79 => "mixed",
        _ => "weak",
    }
}
