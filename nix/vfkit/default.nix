# vfkit with patches that upstream does not have yet.
{ vfkit }:

vfkit.overrideAttrs (old: {
  patches = (old.patches or [ ]) ++ [ ./read-only-shares.patch ];
  # The library that it changes is only there now, in a folder of its own.
  postConfigure = (old.postConfigure or "") + ''
    chmod -R u+w vendor/github.com/Code-Hex
    patch -p1 < ${./half-closed-connections.patch}
    patch -p1 < ${./closed-connections.patch}
  '';
})
