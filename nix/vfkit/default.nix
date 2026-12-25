# vfkit with patches that upstream does not have yet.
{ vfkit }:

vfkit.overrideAttrs (old: {
  patches = (old.patches or [ ]) ++ [ ./read-only-shares.patch ];
})
