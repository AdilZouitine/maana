fn main() {
    divan::main();
}

#[divan::bench(args = [100, 1_000, 10_000])]
fn count(n: i32) -> usize {
    (0..n)
        .filter(|i| probe::positive(divan::black_box(*i - n / 2)))
        .count()
}

#[divan::bench(args=[100, 1_000, 10_000, 100_000])]
fn verify_retry(bencher: divan::Bencher, size: usize) {
    let source = vec![0x80; size];
    let mut append = source.clone();
    append.extend_from_slice(b"new");
    bencher.bench(|| maana_core::merge(divan::black_box(&source), 0, divan::black_box(&append)));
}
