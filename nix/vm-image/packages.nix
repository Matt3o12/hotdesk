# This is a generated file.  Do not modify!
# Following are the Debian packages constituting the closure of: base-files base-passwd bash bsdutils coreutils dash debconf debianutils diffutils dpkg findutils grep gzip hostname init-system-helpers libc-bin login mount ncurses-base ncurses-bin perl-base sed sysvinit-utils tar util-linux apt ca-certificates dbus fakeroot iproute2 kmod openssh-server procps qemu-guest-agent socat sudo systemd systemd-sysv tzdata udev util-linux-extra bash-completion bzip2 curl file git jq less ncurses-term patch ripgrep unzip vim-tiny xz-utils zip zstd

{ fetchurl }:

[

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gcc-14/gcc-14-base_14.2.0-19_arm64.deb";
      sha256 = "34ee90679b018c0e64234747a4c4c0ae6b7f63541115037465a8627c2dfbc594";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gcc-14/libgcc-s1_14.2.0-19_arm64.deb";
      sha256 = "1108bc87879833d6d9a145f22a4a15cddb34e065b4b5f4b97bee586adbac2851";
    })

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/glibc/libc6_2.41-12+deb13u4_arm64.deb";
      sha256 = "8784eda966b189c777a384dac5ce009e8fc9b52d006926c5a013e7fa8aa688cc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/original-awk/original-awk_2025-01-16-1_arm64.deb";
      sha256 = "6dac386d90a2c91d026e11011ee0344a7da9132a72512e000ab3e676e8e8361a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/base-files/base-files_13.8+deb13u7_arm64.deb";
      sha256 = "5330362213dc8b9327a56383104235c269797d5db2fd8688f535298d4c44e4d2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/cdebconf/libdebconfclient0_0.280_arm64.deb";
      sha256 = "8c2976dc62d0f5133018ea62636105335f9b17da77adce7fed1ffb24e2533dba";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/pcre2/libpcre2-8-0_10.46-1~deb13u2_arm64.deb";
      sha256 = "e7d2c997dac145c16457be0fed3d084c98cd030bec7633eec7e5bde6dbb97712";
      name = "libpcre2-8-0_10.46-1deb13u2_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libselinux/libselinux1_3.8.1-1_arm64.deb";
      sha256 = "fc13da4c7783b8f4361d92ef1045931f298d1b0ac78ed1a85c2232615f49fc6f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/base-passwd/base-passwd_3.6.7_arm64.deb";
      sha256 = "c5755fd2cbf76961a1230e708b6bfc12c5400b57f3cd8a255675e9aa11d85848";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/debianutils/debianutils_5.23.2_arm64.deb";
      sha256 = "662d59d9cd0d46f0250ddcd997353be915fbc6be692d7c676c73dc33c90715e8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ncurses/libtinfo6_6.5+20250216-2_arm64.deb";
      sha256 = "2a747f7fff3c2347c357387a7133df997410f07ba1b1df1a1461a97bd7fbc2fc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/bash/bash_5.2.37-2+b10_arm64.deb";
      sha256 = "9e2d2b3646b250f53be79b6128d9cff5e99cc5ff4a8c84e58efab59ad9bb0ddc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libc/libcap2/libcap2_2.75-10+deb13u1+b3_arm64.deb";
      sha256 = "863aa5b9cdf6f80010b48982d4639126b09a89eeef2c0c5c7be226297c811581";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/libsystemd0_257.13-1~deb13u1_arm64.deb";
      sha256 = "d2f63c408549c29eaefb6f4c948393edce99f45ee8e43c991391bef63fb7d54b";
      name = "libsystemd0_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/bsdutils_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "9afcc3e049a66d7f703d092f845c800b767fb9afe9e681e1483eec163aadcb18";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/acl/libacl1_2.3.2-2+b1_arm64.deb";
      sha256 = "10b2399169e42e6d8db55944116cb2ed61caab997cf700acb83de0b0668e5721";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/attr/libattr1_2.5.2-3_arm64.deb";
      sha256 = "25057d7bfba969a76cdf18ae88ce7ff6e664520726ddf02cdde97c03d5e9a43c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gmp/libgmp10_6.3.0+dfsg-3_arm64.deb";
      sha256 = "a27bbc27f119161ea9702c8dd66f54131cdf0d2ca73000f50ea91ef2fdfef0fb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libz/libzstd/libzstd1_1.5.7+dfsg-1_arm64.deb";
      sha256 = "924540bd59fdbfa77a0604360efdaca54411a43daf11c7e002a3c64791b67448";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/z/zlib/zlib1g_1.3.dfsg+really1.3.1-1+b1_arm64.deb";
      sha256 = "209aa5cf671e97b9eb0410844fa6df4cae2e75b0c72e7802ab6c8ece13e6ddef";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssl/openssl-provider-legacy_3.5.7-1~deb13u2_arm64.deb";
      sha256 = "7628954796eb651fc499ad98d4e51435691c2ccce0b5fbae6b198cbece742db4";
      name = "openssl-provider-legacy_3.5.7-1deb13u2_arm64.deb";
    })

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssl/libssl3t64_3.5.7-1~deb13u2_arm64.deb";
      sha256 = "ec131326aa9fa9ec934eca386bc7991f328fe383eaefd3e43bd8901a9199c5ae";
      name = "libssl3t64_3.5.7-1deb13u2_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/coreutils/coreutils_9.7-3_arm64.deb";
      sha256 = "99b2531e8d16e4f2d3f239ae3cb57913ec1f43764d2d6cd5c69154cbb1e57f3e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dash/dash_0.5.12-12_arm64.deb";
      sha256 = "ce4c8688a1a3ea510186ba95aba74d4c49863094e47e1effc0b602839e840c04";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/debconf/debconf_1.5.91_all.deb";
      sha256 = "1ddc7e6c5925f748eefb7ca811d98e049f18c158bb21fbc7e122262ce6011e49";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/diffutils/diffutils_3.10-4_arm64.deb";
      sha256 = "85cfb5576fa43ba2bd2047c53140fb465b929753048e53eb0fe6482ed343a5b9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/t/tar/tar_1.35+dfsg-3.1_arm64.deb";
      sha256 = "c460a8294202ca3802b7c703b0bd70dd8bda1f2fc8785839595cf9d5e060d71b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/bzip2/libbz2-1.0_1.0.8-6_arm64.deb";
      sha256 = "3537fe4fc577a60c8a9568873cd577db7ebc135eb8bb1825f18caf8972d9d2f2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/x/xz-utils/liblzma5_5.8.1-1+deb13u1_arm64.deb";
      sha256 = "6a7b98005f84fc26d66a45e432f70d0793646a734f8c44cd1626b3ffa8edd7c6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libm/libmd/libmd0_1.1.0-2+b1_arm64.deb";
      sha256 = "772e86842fd3fa1816a0cfee4833a73996aaa550461491543b886b9c8f999052";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dpkg/dpkg_1.22.22_arm64.deb";
      sha256 = "1142468e57f69e13d174f517dff739508c61ee97d81c182c120cd6b281d8cdfa";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/findutils/findutils_4.10.0-3_arm64.deb";
      sha256 = "c8b505ce907c293031095b3a237cb231967963b1d5aa8b1699aff45ccec3158a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/grep/grep_3.11-4+b1_arm64.deb";
      sha256 = "6f7257fbec0197bd54b2347861ff01e2c4e8411790b0df20242483615324fe66";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gzip/gzip_1.13-1+deb13u1_arm64.deb";
      sha256 = "02f83e5b4351ab4caa54f0405a334943dcd4986fdce740072bbda7b3c844e1f6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/h/hostname/hostname_3.25_arm64.deb";
      sha256 = "04d1ff24cb605788b59ed30d0052c1039c8bce2fb44c01c3c4b0c6edd4ea7ccc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/i/init-system-helpers/init-system-helpers_1.69~deb13u1_all.deb";
      sha256 = "addf78073e1cbc5a5508937e11d2571055e29835e00ee8fab52a66775649378f";
      name = "init-system-helpers_1.69deb13u1_all.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/glibc/libc-bin_2.41-12+deb13u4_arm64.deb";
      sha256 = "3aba9182d6989d7c512178defdcb9d02b6906816bc8b2778a82a6c39582c880c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/audit/libaudit-common_4.0.2-2+deb13u1_all.deb";
      sha256 = "b9d32e5ff04fd747aacb7d6b3ebbbbf734ddefb2f1695f0b1b2a4b5e51b1052e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libc/libcap-ng/libcap-ng0_0.8.5-4+b1_arm64.deb";
      sha256 = "eb6da83296e4710a8600c1426692ed9b9eadcab7ebd36dbabc2a562b5c1ab691";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/audit/libaudit1_4.0.2-2+deb13u1_arm64.deb";
      sha256 = "3472a1d77e36832ea0bb6509153c721ffc46a96aa0bc25073e7b95571df16196";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libx/libxcrypt/libcrypt1_4.4.38-1_arm64.deb";
      sha256 = "b9aaa808aa3812b3de3e54eb5dfb16762c1779db032604abef2354c02fdc29b8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/db5.3/libdb5.3t64_5.3.28+dfsg2-9_arm64.deb";
      sha256 = "bfef56508d69fd3f940668f6abd0a466a362cabf63c4cc1c787cc58d28f6e92f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/pam/libpam0g_1.7.0-5_arm64.deb";
      sha256 = "2dd0fdc9af8a8a48f0a54581f74005d4d8623baa8aea9ac3d201624c3217b6d3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/pam/libpam-modules-bin_1.7.0-5_arm64.deb";
      sha256 = "8c50ad191934474b5177cba48aed2c4023ec8392ef7096808311315c50b3bfec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/pam/libpam-modules_1.7.0-5_arm64.deb";
      sha256 = "3c6c4b0be396f2a90d150effd480e06674d7d22739fe4c54ffbf95587fe2bcf4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/pam/libpam-runtime_1.7.0-5_all.deb";
      sha256 = "b02792c9ed6174db695a653b95ef3629fdac3a73ba1eff1754ab161b5711bfbf";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/shadow/login.defs_4.17.4-2_all.deb";
      sha256 = "b4bbb8242cbf5588de7aafeb9d578a3dee1db2891f444ab454fd30bd80ccf2b4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/login_4.16.0-2+really2.41.5-0+deb13u1_arm64.deb";
      sha256 = "c0bc34268bc1528b627f8c0cfe1e6d9ca7b4dd00428690a63f1d1b0adb5dc508";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/libblkid1_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "d7d122b4c7a0a8ae6135a1687c9c4ce80a88f9e498c01998f634dd32caab9016";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/libmount1_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "14e2d555459f3c0b1442bb49dd2d266ea202a003198c86f65508a1dbfaa18732";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/libsmartcols1_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "1881ac0bc2a58a52ecbf6e7690b17552233b71e94129db79e2302656b0d22f24";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/mount_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "8b40a9eb9f72647c8732e9264c7328233f8ef8e9d962e516edeb210caa6789b6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ncurses/ncurses-base_6.5+20250216-2_all.deb";
      sha256 = "190e775260a38973c415a36ae99f33ad1b37ea6ca99929d7c5d53843fc23e914";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ncurses/ncurses-bin_6.5+20250216-2_arm64.deb";
      sha256 = "7ac6919efb0effc9004caae758811bfe85bb486a057262822468e90d73d38458";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/perl/perl-base_5.40.1-6+deb13u1_arm64.deb";
      sha256 = "4cee6f6b5b4b501d82118c56aa31bbefc2491415bc03a00e21bdacff2406b288";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/sed/sed_4.9-2+deb13u1_arm64.deb";
      sha256 = "c654fa045de8cc722855b8db59990b703cb7299c897c6e187bf949d42df82b62";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/sysvinit/sysvinit-utils_3.14-4_arm64.deb";
      sha256 = "1366e87a382a6b95a0a7c507b8f1be9b193f772f3428f9f7e0271a217915cfae";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/sqlite3/libsqlite3-0_3.46.1-7+deb13u2_arm64.deb";
      sha256 = "5b09efca71cb7a16d67f5453af3989ae1a84fe6b68c6dd3913de527cb0ca23aa";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/liblastlog2-2_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "934e7f90814e014aa0ab8ffbadef4f31ce44228b7135db9b733f4b68cabfccfc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/libudev1_257.13-1~deb13u1_arm64.deb";
      sha256 = "459b1c9c17cc3c586e90d13d2a991715d498c6eed6c046cabf321021167bc380";
      name = "libudev1_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/libuuid1_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "448ad6b190184dbff24508ef2eda88bd737a5ffc0f9750eb779fcf9885292bea";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/util-linux_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "d427f83a08d46107e8f7d39f1522a8a316e785e45f04ad657d2ecb7570210d84";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/nettle/libnettle8t64_3.10.1-1_arm64.deb";
      sha256 = "16107ce5a7b522da021fa8aba42d42af9c5e90ddabfcda3710aff6ea95808ee0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/nettle/libhogweed6t64_3.10.1-1_arm64.deb";
      sha256 = "cb92d5a51c4fd6c7b7cbb62aaa60c7af830d0bea5b410fb1f47ee685e26944d1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/r/rust-sequoia-sqv/sqv_1.3.0-3+b2_arm64.deb";
      sha256 = "feb611506f420594bf767b1a8748429802ff4f324536ab1154bcc61478b9a8b6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/x/xxhash/libxxhash0_0.8.3-2_arm64.deb";
      sha256 = "66665776740ced6c5ddcb48a89a92b056d0dcb13851e1ff573d2b99b766e5c6c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/l/lz4/liblz4-1_1.10.0-4_arm64.deb";
      sha256 = "f86fa7f8112d56b74f99c4a8baade57a9962d187d7c8e319428e171b2a34d223";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gcc-14/libstdc++6_14.2.0-19_arm64.deb";
      sha256 = "6669b0c52a2e7c6af9adfdabce3ff6e286065cdfbc7b85280862b5f799daebee";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/apt/libapt-pkg7.0_3.0.3_arm64.deb";
      sha256 = "c5aea30677a9c7a56edc92fcba3361f5e8cb31d5cdfedf72fc9d8e4fba150bda";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/debian-archive-keyring/debian-archive-keyring_2025.1_all.deb";
      sha256 = "9ea7778e443144ca490668737a8ab22dd3e748bb99e805e22ec055abeb3c7fac";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libseccomp/libseccomp2_2.6.0-2_arm64.deb";
      sha256 = "013d0af0444177960d5899f4673e35d492f31edfc40cb8d5a82bb56147ab2e35";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/apt/apt_3.0.3_arm64.deb";
      sha256 = "9d88b95c6a6c9880b1bb40aebe7df3b34a0a160a9430d76fac496512a4cf69a6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssl/openssl_3.5.7-1~deb13u2_arm64.deb";
      sha256 = "ff38f9e4fdbfef72d9cb31088e5e42f58c83c2fb1d1bbb4e4b4c9adc53c17100";
      name = "openssl_3.5.7-1deb13u2_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/ca-certificates/ca-certificates_20250419_all.deb";
      sha256 = "ef590f89563aa4b46c8260d49d1cea0fc1b181d19e8df3782694706adf05c184";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/libdbus-1-3_1.16.2-2_arm64.deb";
      sha256 = "ca6bb5f2047ad58d274cb7d14216035a07d8e5aae6f6a0122c4f6293c9c39515";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/dbus-bin_1.16.2-2_arm64.deb";
      sha256 = "4d8423744f34150c6f20959a868bed986fd0e39740a29c48f65c6da60fa2b328";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/dbus-session-bus-common_1.16.2-2_all.deb";
      sha256 = "98bd27836c7170839ed9c84b00daad9ed7155bd3d42e3f0ec3faf497aafa5f5f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/apparmor/libapparmor1_4.1.0-1_arm64.deb";
      sha256 = "6e5ec85de21bd5f489327e6d2c85c2825e82ff6f4581dc936704d022a1f164af";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/e/expat/libexpat1_2.8.3-1~deb13u1_arm64.deb";
      sha256 = "c3248c4beb721c8290e6e34527ae56b1fc965aa6a14982ca602df4458ef0854e";
      name = "libexpat1_2.8.3-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/dbus-daemon_1.16.2-2_arm64.deb";
      sha256 = "74650cdf706f6a782f9bb486237c210454a39ebf840e3260492e557013931739";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libb/libbsd/libbsd0_0.12.2-2_arm64.deb";
      sha256 = "6827c1b3ad8dcbf3478803f9150359433e3376a3bde01c4503888a22eb3924e3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libsemanage/libsemanage-common_3.8.1-1_all.deb";
      sha256 = "65375d886749c236bd1da4d9990b7c2469d2fe66019a28e5614f6814376d3dcb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libsepol/libsepol2_3.8.1-1_arm64.deb";
      sha256 = "0119cbb4d12a6b5093430a00714019bac87a446f34f21d834453742f1af35b8b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libsemanage/libsemanage2_3.8.1-1_arm64.deb";
      sha256 = "ed73a76d3c39ac5cbd0a447527bba3dc33d3ec3785af7583b70ab41f85fc0243";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/shadow/passwd_4.17.4-2_arm64.deb";
      sha256 = "a6863055a3d53bf805dd0048b836e4b7a3d14a899b832a50d577b047da4202d8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/a/adduser/adduser_3.152_all.deb";
      sha256 = "e50984d2e1ef6300e3fd51303839842189a077b10cb5cadff1923df10c61c493";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/dbus-system-bus-common_1.16.2-2_all.deb";
      sha256 = "262e9ec8aae4e38bfa341648f9498b29280a81458601e1c265a36a24771d120a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dbus/dbus_1.16.2-2_arm64.deb";
      sha256 = "984e4c740ecd258e862eae9d0aed11ff75f83eff60b95ab27cb6c9a7dd0028c1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/fakeroot/libfakeroot_1.37.1.1-1_arm64.deb";
      sha256 = "418dd0c1c6c45011476f66da625f72b6cf72b45dcd838b631c2c7ed1ba0fb09c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/fakeroot/fakeroot_1.37.1.1-1_arm64.deb";
      sha256 = "12033a4b5d561769b89cea9346b94e516e03863b3d7180c24f0dd178d50606df";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/e/elfutils/libelf1t64_0.192-4_arm64.deb";
      sha256 = "815b4265c7d6c89c5bbad456bdeed7af893da6912c9d16cf4c581001927c0e37";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libb/libbpf/libbpf1_1.5.0-3_arm64.deb";
      sha256 = "1ca7f600fb8e723a41d6b8220370a6e441f91a1ac513cd59cfeaf4eb2f5136ec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libm/libmnl/libmnl0_1.0.5-3_arm64.deb";
      sha256 = "f21bb29056e9ede0031cc411ffa3b1272858fa4b950e1cd9e50756c5c2ece97f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/krb5/libkrb5support0_1.21.3-5+deb13u1_arm64.deb";
      sha256 = "6381bcb54e58854f9ebac2dfa580c3d6112d01b4ca3f725e7263b9374f79608e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/e/e2fsprogs/libcom-err2_1.47.2-3+b12_arm64.deb";
      sha256 = "1acba7e14a17a3f4b8008454e1a75840a5cdff4259d3c1d369092d82089ea0d8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/krb5/libk5crypto3_1.21.3-5+deb13u1_arm64.deb";
      sha256 = "2453e8d4fa3b91b868d5bc10e84a15ad9c7bc4e4cb49379cb1f560bdce50db4a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/keyutils/libkeyutils1_1.6.3-6_arm64.deb";
      sha256 = "5e680f317a6613161986417fb3ed63007c9228343f5ac2348551b103cc7fd7b4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/krb5/libkrb5-3_1.21.3-5+deb13u1_arm64.deb";
      sha256 = "1f5c46480abf894f662d894696c8a6c6510c2b20616cd453e88b27b11d3be25d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/krb5/libgssapi-krb5-2_1.21.3-5+deb13u1_arm64.deb";
      sha256 = "70803e8f5b9dd0a7167671bdd0b3cd05642384c1fc49e8270d340d85bf6c7d4c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libt/libtirpc/libtirpc-common_1.3.6+ds-1_all.deb";
      sha256 = "300f582e2c9151a8d329568c705cadc76252c417147312fe331c4560d2c7a6c3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libt/libtirpc/libtirpc3t64_1.3.6+ds-1_arm64.deb";
      sha256 = "ae390ce96435829f0d5252305fb9b22001f5bcc85477e452373ddb2a4fa4dbc1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/i/iptables/libxtables12_1.8.11-2_arm64.deb";
      sha256 = "b200a559a4ae1b4ebcee4fb0fcaef6a16ef01abbe3da8887de15e800b1a6440d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libc/libcap2/libcap2-bin_2.75-10+deb13u1+b3_arm64.deb";
      sha256 = "13f824b9d3dd08aabfd3374c04b80da79f6be2cc94329d4fca3c098799662bcd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/i/iproute2/iproute2_6.15.0-1_arm64.deb";
      sha256 = "6750637e683afeef92690c7a136bace6c277066d644aa0da0adc08e2d6785af6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/kmod/libkmod2_34.2-2_arm64.deb";
      sha256 = "01d2bf4ead7f6da5aca7f1ecc108cbe858a349ca55368742ead758fa7383e10a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/k/kmod/kmod_34.2-2_arm64.deb";
      sha256 = "fd7300fcb8b93cc5f77aa439ee539ceb8050f5cf1d22d86e85179d04f7de5b6f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/l/lsb/lsb-base_11.6_all.deb";
      sha256 = "f8bedd167280e76636df3a1bc023cd2906d458916c1af4c1d7912c5b971fc642";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libe/libedit/libedit2_3.1-20250104-1_arm64.deb";
      sha256 = "496c31df89fac9cb7e98102fcc21daf887376dcd9914f6322c86dd5bd4360ff1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libc/libcbor/libcbor0.10_0.10.2-2_arm64.deb";
      sha256 = "5e129095192ff766884e5ed13260644e510d20ed6b4facc47809bf2cb630117d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libf/libfido2/libfido2-1_1.15.0-1+b1_arm64.deb";
      sha256 = "510f81957f2905c57d3d8681c3ed9bf68a17bfb254d721a578c88edd8158477c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssh/openssh-client_10.0p1-7+deb13u4_arm64.deb";
      sha256 = "e900c13c9a5267714fc2c2c1f369fe4a667c7dd4031266b1480250320f0bfcfb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssh/openssh-sftp-server_10.0p1-7+deb13u4_arm64.deb";
      sha256 = "c949831340f9af9e70a6dab740fc9cdff6dd0b249bf9d7d640f6486036476e05";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ncurses/libncursesw6_6.5+20250216-2_arm64.deb";
      sha256 = "72121aeb08be2d915da321ddfae74f62a0764286f336279b2c2609ba07496d6d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/procps/libproc2-0_4.0.4-9_arm64.deb";
      sha256 = "e81069b58fe82223c71fcd74c760cb0fd3b0e61792fbaf2e5675fd948dc16dba";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/procps/procps_4.0.4-9_arm64.deb";
      sha256 = "9afd4ad2e8da92322715114fb9555c63ce92f6c72bf72867e76ab2d6a7a3b541";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libt/libtext-charwidth-perl/libtext-charwidth-perl_0.04-11+b4_arm64.deb";
      sha256 = "72a9c2131b8dc3a124b778d1e7a606201388bf20203f12b571f4ea58ee362880";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libt/libtext-wrapi18n-perl/libtext-wrapi18n-perl_0.06-10_all.deb";
      sha256 = "17f98c7c09af8ac3bdbfd5a5dad32f3f51c71b02cdfc411366f49092a395de85";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/sensible-utils/sensible-utils_0.0.25_all.deb";
      sha256 = "873a9b73c3478cc3148cdbf5cc2084949a0a8e4fa16131d1cbc895d2f1f3470e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/ucf/ucf_3.0052_all.deb";
      sha256 = "ab5a6d5a621ad07034ce29d0c2587e6e267ecd2975458b2c8a7d0ada77dcb95b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/d/dh-runit/runit-helper_2.16.4_all.deb";
      sha256 = "8a5866d3036a1645a1cff2bfe7dcf5b62e8d2c30ec31a115d4ccd2486645a54e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/libsystemd-shared_257.13-1~deb13u1_arm64.deb";
      sha256 = "b48df445566ff6c39395c9fc571524c9e03803bc2e434d7869fc21e723c64b4d";
      name = "libsystemd-shared_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/systemd_257.13-1~deb13u1_arm64.deb";
      sha256 = "dcc3ba37f0488ecd513820035b4efc300e198849f5b6437a9bac9c2f307149ab";
      name = "systemd_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/t/tcp-wrappers/libwrap0_7.6.q-36_arm64.deb";
      sha256 = "fd2e54582a07fba9c8a6f78c68dcc6d3c8cf1c70632a68124394bde4dccf52ea";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/w/wtmpdb/libwtmpdb0_0.73.0-3+deb13u1_arm64.deb";
      sha256 = "6c1e8bcf1192048b0c4d4fcff83debda41b609a0917017aa3faeb47401b1a62e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openssh/openssh-server_10.0p1-7+deb13u4_arm64.deb";
      sha256 = "6da10564d3747e5f8fcca9595e154d863fdef786c3384ccd24e518c1fc45e41d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gcc-14/libatomic1_14.2.0-19_arm64.deb";
      sha256 = "7ccff90234484bf21ae5ecb79d25b6a84b2f4038f65dd139085b2e3a937cd8dc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libf/libffi/libffi8_3.4.8-2_arm64.deb";
      sha256 = "d84a783b818f2386627604e64b793eb4ac5bb9ea1ba321a194a1c9c82fe09a01";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/glib2.0/libglib2.0-0t64_2.84.4-3~deb13u5_arm64.deb";
      sha256 = "d446f0ea85fb9dc411219ce861e59e5eabe1981c796918771a7d2aa97cc72481";
      name = "libglib2.0-0t64_2.84.4-3deb13u5_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/numactl/libnuma1_2.0.19-1_arm64.deb";
      sha256 = "23bd0d4ecdc8cb44438791c10aab969bc9eb11a4b635aae573376c4e23994ff5";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libu/liburing/liburing2_2.9-1_arm64.deb";
      sha256 = "523dfbe829acf3aeae6df81528426a75995944923fd6bd35f6ccd0332034c713";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/q/qemu/qemu-guest-agent_10.0.13+ds-0+deb13u1_arm64.deb";
      sha256 = "c8f5c9563813647af363c7cedd7c14f012b43bda77e269b3b91145d5ca905ec4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/socat/socat_1.8.0.3-1+deb13u1_arm64.deb";
      sha256 = "7efdac975d8b3b4e30aa684cffcb5e2c8b97ac7de75528568ba21b0b193ca5cd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/sudo/sudo_1.9.16p2-3+deb13u2_arm64.deb";
      sha256 = "907d333f72f3369b2ceda64dbcfccf0dc515543b76ac68d5c901e309f118709b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/systemd-sysv_257.13-1~deb13u1_arm64.deb";
      sha256 = "af3c883fabc97850c7afe9489a9e1808b4db2d9cfdc4dc1639da9e1b0356c97b";
      name = "systemd-sysv_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/t/tzdata/tzdata_2026c-0+deb13u1_all.deb";
      sha256 = "813b9bbbe14ccda2b24617b8bade0ade4d745957e75921766c153d249886bd4c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/s/systemd/udev_257.13-1~deb13u1_arm64.deb";
      sha256 = "eed77ec245475039937d5c2d5ae3bbd7241420f21277a2edbb28c60cf9fec1ca";
      name = "udev_257.13-1deb13u1_arm64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/util-linux/util-linux-extra_2.41.5-0+deb13u1_arm64.deb";
      sha256 = "541f8442351445839b73f4c2dad86403a68910a7acd0dfc9c24aab6e90ff7912";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/bash-completion/bash-completion_2.16.0-7_all.deb";
      sha256 = "e94b49cbfeccbf620effb20f4e9968bbbe6a5acbe0a5d7140ba394249060464a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/bzip2/bzip2_1.0.8-6_arm64.deb";
      sha256 = "9fa8514c3fb3f363e7fa8bc85f699aaf15e747afaf220c57b978e9b74fd568bc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/b/brotli/libbrotli1_1.1.0-2+b7_arm64.deb";
      sha256 = "10270398c4842e71c72b4081fa1761728b3225d6c8dce7c58d5baafe58a5e18f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libu/libunistring/libunistring5_1.3-2_arm64.deb";
      sha256 = "4847467a0e47039837895e88f5a99a4a86a3d8266be40c3c896fc7c10d552dc7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libi/libidn2/libidn2-0_2.3.8-2_arm64.deb";
      sha256 = "d2e5cef812f15db1eeb35f0a193158ee102a9e94284036c0e293521f2761d2d7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/cyrus-sasl2/libsasl2-modules-db_2.1.28+dfsg1-9_arm64.deb";
      sha256 = "ed6eb05f8ded71ab16a0369845805b373fc8a71c0e7d33f73fa2fb11e83a1977";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/cyrus-sasl2/libsasl2-2_2.1.28+dfsg1-9_arm64.deb";
      sha256 = "6431628c62524c8397255c1c4a7c7ef63661b801f3be9a59ad41e7a2e46e6210";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/o/openldap/libldap2_2.6.10+dfsg-1_arm64.deb";
      sha256 = "38fae6af20d41e4b0a8ea1b96d0b81a7a5551a61595bc866c9af870eadfdf1bd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/nghttp2/libnghttp2-14_1.64.0-1.1+deb13u1_arm64.deb";
      sha256 = "ca222b98d5bef2193c05a1e736d0619798ba7a8f8e92526f3e1d06edcd0bf751";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/nghttp3/libnghttp3-9_1.8.0-1_arm64.deb";
      sha256 = "26bfb8d1bead043f57d95663bab02f7611e7078fb7cf71383fa480c4b4c24d81";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libp/libpsl/libpsl5t64_0.21.2-1.1+b1_arm64.deb";
      sha256 = "7ea03d8a7d16edce7b1b1e94980c058c0f1fb3c595eb9154b0e8590d0e7f75af";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/p11-kit/libp11-kit0_0.25.5-3_arm64.deb";
      sha256 = "78bfc746e68a5217e845f488f69100ed89d10c8886fbd3ffce937acb6a7d88fb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libt/libtasn1-6/libtasn1-6_4.20.0-2+deb13u1_arm64.deb";
      sha256 = "e421da949cd26245f24c594265d6a01900b5e060e80793f68b977f7bfaa009ef";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gnutls28/libgnutls30t64_3.8.9-3+deb13u4_arm64.deb";
      sha256 = "337ef41ab360015d051d6a07f85f8aa6706b35712e3dea23157eba9c902196e2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/r/rtmpdump/librtmp1_2.4+20151223.gitfa8646d.1-2+b5_arm64.deb";
      sha256 = "20d52d20c4834158e956ae8e1d42a61d22330062052116d5422daa2d3b1d433b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libs/libssh2/libssh2-1t64_1.11.1-1+deb13u2_arm64.deb";
      sha256 = "245565f4ce5493d67a3c54e26bc3d9cf28b1b70eeb912de7cda61af52268017d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/curl/libcurl4t64_8.14.1-2+deb13u5_arm64.deb";
      sha256 = "af72e1cd69240a42a76a578e6902b65f9fa641f5e7352e4bfa0ec5aa38d25204";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/curl/curl_8.14.1-2+deb13u5_arm64.deb";
      sha256 = "3ea9ea868ffaddb2aba840b52dcd1e59b74dbe625f0c4c4e2458c9d01bc03e6f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/file/libmagic-mgc_5.46-5_arm64.deb";
      sha256 = "3b09b5391373b137ea8c881fafdf708d621816c27cd546edaaf559204490ab5d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/file/libmagic1t64_5.46-5_arm64.deb";
      sha256 = "c37244e188d63139b0e7d175a1d8e81253a6b505dac7b5c14e2fd9142f1f5672";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/f/file/file_5.46-5_arm64.deb";
      sha256 = "6160ce90e6246a12eb644685dde480d6d7383bb733fa3b3e16b171348d05ba26";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ngtcp2/libngtcp2-16_1.11.0-1+deb13u1_arm64.deb";
      sha256 = "1ced2874229e4a503060c244730baf75e61b1d5444472b10e5022f1594f4ab88";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ngtcp2/libngtcp2-crypto-gnutls8_1.11.0-1+deb13u1_arm64.deb";
      sha256 = "4a220245385ec7222f4a20e444532808b90139b70ea9c7eeab179c927a27b37f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/c/curl/libcurl3t64-gnutls_8.14.1-2+deb13u5_arm64.deb";
      sha256 = "e7907dba88227fa61f86e1e3ea198c770cb0a255d506f31d9564278dfba3c898";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/perl/perl-modules-5.40_5.40.1-6+deb13u1_all.deb";
      sha256 = "4c46cdd8f3135aa1c95f07e817f8e5d9be590687441ac1c27e3a8c49400f35ce";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gdbm/libgdbm6t64_1.24-2_arm64.deb";
      sha256 = "329efe726e24a413b9933e298ce24d255973ec111eea0ca721157968fd24156a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/gdbm/libgdbm-compat4t64_1.24-2_arm64.deb";
      sha256 = "266b9a9e8d1ecc4393ebd29bec7e7c0fe1505b1d8755033af9e15df161316627";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/perl/libperl5.40_5.40.1-6+deb13u1_arm64.deb";
      sha256 = "b3cf688efb6096b2f3d95e96ad5b216602146ad11f792c1f3b2f66b5556241d9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/perl/perl_5.40.1-6+deb13u1_arm64.deb";
      sha256 = "7f15c34267346a0da41b9fe36d509d70dfb8d39561d275c4f4c53d429290f6d2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libe/liberror-perl/liberror-perl_0.17030-1_all.deb";
      sha256 = "06110a972bdc52f6c6d6615dddbe97f836c61d0e36c685ef4107c2eaa81f871f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/git/git-man_2.47.3-0+deb13u1_all.deb";
      sha256 = "b58306b60e1dff920e1e18bc7e1e499f2ef75184190ab3d98657b165969bf7c9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/g/git/git_2.47.3-0+deb13u1_arm64.deb";
      sha256 = "8c6b1e96b226211260d7814472215a8a1ed38ee37400c421d454391c1807cb5a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libo/libonig/libonig5_6.9.9-1+b1_arm64.deb";
      sha256 = "137e708575c0622d347815d19cb471a107546b16e9602805ee27afad7bba107f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/j/jq/libjq1_1.7.1-6+deb13u3_arm64.deb";
      sha256 = "b8bf914f7106442f4a42db26867750b7fe031d11b2abff944822872386371ddf";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/j/jq/jq_1.7.1-6+deb13u3_arm64.deb";
      sha256 = "d35bc9f804784d39e7b89e63314a80f113d8a7ccbeb36cf0d3cc01c3a65312e2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/l/less/less_668-1_arm64.deb";
      sha256 = "dbce2dd7c649fc7a4273f173c8260fc595b05c56cc2ea859298fbb96d6749fed";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/n/ncurses/ncurses-term_6.5+20250216-2_all.deb";
      sha256 = "bd6104ab13bd008b4bd5aaf8740fd9f5168ca5199a72fe1c3e984fe49286fbb6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/p/patch/patch_2.8-2_arm64.deb";
      sha256 = "182ad723623dcd02dfe5054f3515a26d8bf4a9cce717f03e3e514c02cb9e59e8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/r/rust-ripgrep/ripgrep_14.1.1-1+b4_arm64.deb";
      sha256 = "9b4f347ba2320b22cba217cc4b078536596cc6a1409df001fc560ad3fa396609";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/u/unzip/unzip_6.0-29+deb13u1_arm64.deb";
      sha256 = "b455bc70ff59f790c619802f921fc5bd22ab25acb6394fd7505f34b93c5b2cdb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/v/vim/vim-common_9.1.1230-2_all.deb";
      sha256 = "bcf7e3e675cbc4eed1f444ea3a6dfbf420eae141615b0d35cee24cf23e18aa18";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/v/vim/vim-tiny_9.1.1230-2_arm64.deb";
      sha256 = "1b2c9db8269961cdb55ab4c1e91994013a33825bc6d5d5d40a5f6136a8687992";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/x/xz-utils/xz-utils_5.8.1-1+deb13u1_arm64.deb";
      sha256 = "07b6145c6c934d744c712c252b293ce506d427ea127c7f77b711c518aead54b3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/z/zip/zip_3.0-15+deb13u1_arm64.deb";
      sha256 = "0cc7c9eaa48a761918e2e419693f4d1baf56ea5f6166c06c7e0c63ad551c87c0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261006T082722Z/pool/main/libz/libzstd/zstd_1.5.7+dfsg-1_arm64.deb";
      sha256 = "715696637b45bf1c30230f1c97f9ffdc9af18ead053564d9349f92accccbe988";
    })

  ]

]
