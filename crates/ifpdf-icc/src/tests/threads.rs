//! A8 `ifpdf-icc`: determinism and threads. `apply(&self)`: one transform is shared between threads
//! (R3).

use super::{FOGRA39, PAIRS, SRGB, XorShift, input, profile, run};
use crate::{Limits, Model, Options, Transform};

fn apply(t: &Transform, data: &[u16], out_channels: usize, in_channels: usize) -> Vec<u16> {
    let mut out = vec![0u16; data.len() / in_channels * out_channels];
    t.apply(data, &mut out).unwrap();
    out
}

/// One `Transform` in 8 threads, each with its own input: the outputs equal the single-thread run;
/// the memory count changes neither with 1,000 calls nor with the threads.
#[test]
fn shared_transform_across_threads() {
    let src = profile(SRGB);
    let dst = profile(FOGRA39);
    let t = Transform::new(
        &src,
        Model::Rgb,
        &dst,
        Model::Cmyk,
        &Options::default(),
        &Limits::default(),
    )
    .unwrap();
    let inputs: Vec<Vec<u16>> = (0..8u64)
        .map(|i| {
            let mut rng = XorShift(0xA8A8_0000_0000_0001 + i);
            (0..3 * 30_000).map(|_| (rng.next() >> 48) as u16).collect()
        })
        .collect();
    let single: Vec<Vec<u16>> = inputs.iter().map(|d| apply(&t, d, 4, 3)).collect();

    let before = t.memory();
    let small = &inputs[0][..3 * 64];
    for _ in 0..1000 {
        apply(&t, small, 4, 3);
    }
    assert_eq!(t.memory(), before, "1,000 apply calls");

    let threaded: Vec<Vec<u16>> = std::thread::scope(|s| {
        let handles: Vec<_> = inputs
            .iter()
            .map(|d| s.spawn(|| apply(&t, d, 4, 3)))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(threaded, single);
    assert_eq!(t.memory(), before, "after 8 threads");
}

/// One `Profile` in 8 threads, each builds its own transform: the outputs are equal.
#[test]
fn shared_profile_across_threads() {
    let pair = &PAIRS[0];
    let src = profile(pair.src);
    let dst = profile(pair.dst);
    let data = input(pair.src_model);
    let expected = run(pair, &Options::default(), &Limits::default(), &data);
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let t = Transform::new(
                        &src,
                        pair.src_model,
                        &dst,
                        pair.dst_model,
                        &Options::default(),
                        &Limits::default(),
                    )
                    .unwrap();
                    apply(
                        &t,
                        &data,
                        pair.dst_model.channels(),
                        pair.src_model.channels(),
                    )
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), expected);
        }
    });
}

/// Twice — byte-equal.
#[test]
fn twice_is_identical() {
    for pair in &PAIRS {
        let data = input(pair.src_model);
        let a = run(pair, &Options::default(), &Limits::default(), &data);
        let b = run(pair, &Options::default(), &Limits::default(), &data);
        assert_eq!(a, b, "{}", pair.name);
    }
}
