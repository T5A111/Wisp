# Wisp allocator experiment

Based on [Servo components/allocator at de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/allocator), MPL-2.0. The local manifest expands upstream workspace dependencies. The upstream build script and optional allocation tracker are unchanged.

On Windows the root feature `allocator-mimalloc` enables `wisp-mimalloc` here. Servo retains the sole Rust global allocator declaration. Its size callback uses the same allocator as the Rust heap. Foreign addresses outside mimalloc regions contribute zero. The region predicate cannot validate a dangling or interior pointer. Callers must supply live allocation bases. No CRT override, heap redirection or forced collection is enabled.

The default Windows path retains Servo's System allocator and its original aligned-block convention. The other platforms keep the upstream implementations. When updating Servo, review all size callbacks and any new cross-language ownership transfers before enabling the feature.
