# Called from Rust alone, which R8 does not see.
-keep, includedescriptorclasses class org.rustls.platformverifier.** { *; }
