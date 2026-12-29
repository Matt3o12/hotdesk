- Without `/run/rosetta`, programs for `x86_64` (`amd64`) end with "Exec format error". On a Mac, the user can turn
  them on in the same way, with `hotdesk --rosetta` or the section `[rosetta]`. They need libraries for `x86_64`, which
  this system does not have. Containers and packages from Nix contain them.
