fn main() {
    divan::main();
}

#[divan::bench(args = [100, 1_000, 10_000])]
fn count(n: i32) -> usize {
    (0..n)
        .filter(|i| probe::positive(divan::black_box(*i - n / 2)))
        .count()
}
