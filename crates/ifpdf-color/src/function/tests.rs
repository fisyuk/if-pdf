//! Unit tests of functions: a single rounding of `f32::mul_add` (brief R15, A2 'FMA').

/// Hard `mul_add` inputs: the remainder of the product a·b − fl(a·b) is exactly representable in
/// float, so a single rounding gives it, and two (the product, then the addition) give 0. Compared
/// with the computation in f64, where a·b and the sum are exact.
#[test]
fn mul_add_rounds_once() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut differing = 0;
    for _ in 0..100_000 {
        let a = 1.0 + (next() >> 41) as f32 / (1u64 << 23) as f32;
        let b = 1.0 + (next() >> 41) as f32 / (1u64 << 23) as f32;
        let product = a * b;
        let c = -product;
        let once = a.mul_add(b, c);
        let exact = (f64::from(a) * f64::from(b) + f64::from(c)) as f32;
        assert_eq!(once.to_bits(), exact.to_bits(), "a = {a:e}, b = {b:e}");
        if once != a * b + c {
            differing += 1;
        }
    }
    assert!(differing > 90_000, "differing pairs {differing}");
    // A manual case: (1 + 2⁻¹²)² − 1 = 2⁻¹¹ + 2⁻²⁴ with one rounding, 2⁻¹¹ with two.
    let a = 1.0 + 2f32.powi(-12);
    assert_eq!(a.mul_add(a, -1.0), 2f32.powi(-11) + 2f32.powi(-24));
    assert_eq!(a * a - 1.0, 2f32.powi(-11));
}
