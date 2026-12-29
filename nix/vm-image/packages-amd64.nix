# This is a generated file.  Do not modify!
# Following are the Debian packages constituting the closure of: base-files base-passwd bash bsdutils coreutils dash debconf debianutils diffutils dpkg findutils grep gzip hostname init-system-helpers libc-bin login mount ncurses-base ncurses-bin perl-base sed sysvinit-utils tar util-linux apt ca-certificates dbus fakeroot iproute2 kmod openssh-server procps qemu-guest-agent socat sudo systemd systemd-sysv tzdata udev util-linux-extra bash-completion bsdextrautils bzip2 curl fd-find file gettext-base git git-lfs jq less lsof ncurses-term netcat-openbsd patch psmisc python3 python3-venv ripgrep rsync sqlite3 tree unzip vim-tiny wget xz-utils zip zstd docker.io docker-cli docker-buildx docker-compose

{ fetchurl }:

[

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gcc-14/gcc-14-base_14.2.0-19_amd64.deb";
      sha256 = "5b6825de4263824b78c4c51f6476414f3b4e89c2ab63e81dc8b9b5501e867cf6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gcc-14/libgcc-s1_14.2.0-19_amd64.deb";
      sha256 = "3c71917b490d1a17aed43196a2787a256ecf060526cdb20216a74bedc061b150";
    })

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/g/glibc/libc6_2.41-12+deb13u6_amd64.deb";
      sha256 = "e9bb3497fa0def62266ef6300d07ce830ef52d52922352723417d3719ef87f0e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/o/original-awk/original-awk_2025-01-16-1_amd64.deb";
      sha256 = "220e09441ee61bd73cf34502de7505f924b4dc459f4b11ba3c1af8734a5e9254";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/base-files/base-files_13.8+deb13u8_amd64.deb";
      sha256 = "f5a0546098f38bad5843380521781fe7214e5a283d3bed63f79c505545f262af";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/cdebconf/libdebconfclient0_0.280_amd64.deb";
      sha256 = "25acadc8b394bc86d05df16e70975e523f8f839a7d8d6d5e22c1cafdcef741aa";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/pcre2/libpcre2-8-0_10.46-1~deb13u3_amd64.deb";
      sha256 = "e226f661d918f04daf38cdbc4806b7ed7d6ef95c7eb0ade692fc350e31970040";
      name = "libpcre2-8-0_10.46-1deb13u3_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libselinux/libselinux1_3.8.1-1_amd64.deb";
      sha256 = "68bb8d32bd8d6d7d2f5952a169db03d1484b46ae1e52abccdec42a19dccea5d5";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/base-passwd/base-passwd_3.6.7_amd64.deb";
      sha256 = "cf31c6956ab5f65815d9d9ea1615c4f78ecd2893c31119658248a4756cee83e7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/debianutils/debianutils_5.23.2_amd64.deb";
      sha256 = "720e43fda316676076498b4224ad3318049deafe60cc7c601011048de03ee97d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ncurses/libtinfo6_6.5+20250216-2_amd64.deb";
      sha256 = "8b9f6a7983e9418564e48a627518de4c03917b56efe68d7f3e93bd8fffa1cc10";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/bash/bash_5.2.37-2+b10_amd64.deb";
      sha256 = "2fd7b04f1b7caa29c4e683f5216e6af354a41e3cdcf6e75394d7cda680f9ab82";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libc/libcap2/libcap2_2.75-10+deb13u1+b3_amd64.deb";
      sha256 = "89fc4d34fc7a28ad6f0fcd0c561ab253b9dedf6f77f5a000b47c276c8295bf67";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/libsystemd0_257.13-1~deb13u1_amd64.deb";
      sha256 = "ab0d4127b5e46e6f8c015a1db15a62ba9ae274cdefa150083adf90ada0600ea1";
      name = "libsystemd0_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/bsdutils_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "d935a5102752a1108bdf1e815c89a84ac88d1949bf049a784178f946a09b14da";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/acl/libacl1_2.3.2-2+b1_amd64.deb";
      sha256 = "08074f01e384bc07c0c2d79a58cf4a6523f71cf75d1808101c79617656c9a39d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/attr/libattr1_2.5.2-3_amd64.deb";
      sha256 = "606b5ee12ea2786be607a17f40c1fb5e65c76ceaff66665bdf8f8c6c1b71d1fb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gmp/libgmp10_6.3.0+dfsg-3_amd64.deb";
      sha256 = "d0d0265eb01770f17afd0f7c8c0622f80479dcfbbe13653a0debeec61464e622";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/libz/libzstd/libzstd1_1.5.7+dfsg-1+deb13u1_amd64.deb";
      sha256 = "23a6f8a774d5dceda5f759b4ecdcdd652dfbefbf8271912e6a7ab0ee3250dc75";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/z/zlib/zlib1g_1.3.dfsg+really1.3.1-1+deb13u1_amd64.deb";
      sha256 = "8c27c342230503b73dfde629642c3b352e87b554e06d60cf58772f236a305ceb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/o/openssl/openssl-provider-legacy_3.5.10-1~deb13u1_amd64.deb";
      sha256 = "15c713d20c7a6793d71cd1fc701410d4dd263ca4dd993361387dce1d48bb0bda";
      name = "openssl-provider-legacy_3.5.10-1deb13u1_amd64.deb";
    })

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/o/openssl/libssl3t64_3.5.10-1~deb13u1_amd64.deb";
      sha256 = "0637cf06d62cb22ef7b285b2e9b43a2ad6c27efcd6cc477e4b17115ded573031";
      name = "libssl3t64_3.5.10-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/coreutils/coreutils_9.7-3_amd64.deb";
      sha256 = "1299ab6f9389a288eb2f5f3dd222c26cc777b9a2d5ecb6ee4cbd340cebcdada2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/dash/dash_0.5.12-12_amd64.deb";
      sha256 = "a8902cb6d8650134764a25fb80aec8589d858ef71ece1680a62e84816c37bb04";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/debconf/debconf_1.5.91_all.deb";
      sha256 = "1ddc7e6c5925f748eefb7ca811d98e049f18c158bb21fbc7e122262ce6011e49";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/diffutils/diffutils_3.10-4_amd64.deb";
      sha256 = "d3412669f7ae53ba895c3a509620ea7494ec1a36faa204c5215442ced381a479";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/t/tar/tar_1.35+dfsg-3.1_amd64.deb";
      sha256 = "214c02e1aa291076a3147b8a4c4cae02fadf4c67df629186e3e313726faef1de";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/bzip2/libbz2-1.0_1.0.8-6_amd64.deb";
      sha256 = "cba4cda04244b5e481bb15524bc3c983a7d1b6f330013b9b381706a2fcb65310";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/x/xz-utils/liblzma5_5.8.1-1+deb13u2_amd64.deb";
      sha256 = "b38acab30f295bf1066a6632e31cbd0a1980f2924b38040cda131d5dea5384ec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libm/libmd/libmd0_1.1.0-2+b1_amd64.deb";
      sha256 = "7244ec3839b61fac0c1884fe08aaa040f26e8f1f35f1f5d3482eacefd30d1b44";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/dpkg/dpkg_1.22.22_amd64.deb";
      sha256 = "3e800c6d75e8e709007ed1c356e5fa8509a75c1694fb0a1183709abc9cfdc1f3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/findutils/findutils_4.10.0-3_amd64.deb";
      sha256 = "3edf02b016456b6a98cefdbab99c5ce6f829b786f63affe970badea221aecfc7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/grep/grep_3.11-4_amd64.deb";
      sha256 = "2d78ed07d86a530ebf538f05cb2415f37c8daf908596bc32fc2563cc7e88c55a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gzip/gzip_1.13-1+deb13u1_amd64.deb";
      sha256 = "74cf12212beee4ab8d473bdc0107abf9e8cef737492198e2f4944a19f142b0ac";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/h/hostname/hostname_3.25_amd64.deb";
      sha256 = "9c2a27e5d4d87137211fe46631b05b2ee8892ec76aae926304e4485ba02e1015";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/init-system-helpers/init-system-helpers_1.69~deb13u1_all.deb";
      sha256 = "addf78073e1cbc5a5508937e11d2571055e29835e00ee8fab52a66775649378f";
      name = "init-system-helpers_1.69deb13u1_all.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/g/glibc/libc-bin_2.41-12+deb13u6_amd64.deb";
      sha256 = "dd40c7d860e114b554160c0c2834b91dd2d8f01d0ed20c7c429621aee15dd3b0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/audit/libaudit-common_4.0.2-2+deb13u1_all.deb";
      sha256 = "b9d32e5ff04fd747aacb7d6b3ebbbbf734ddefb2f1695f0b1b2a4b5e51b1052e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libc/libcap-ng/libcap-ng0_0.8.5-4+b1_amd64.deb";
      sha256 = "20a9e4b0619a3eb2566338223bed135dde5a601eaa2f8fdd5f20b94506addcac";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/audit/libaudit1_4.0.2-2+deb13u1_amd64.deb";
      sha256 = "3d1dd3f031a56f01b747e2acc0e14575212580e6fa63d800c44cb0a31f1edfd7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libx/libxcrypt/libcrypt1_4.4.38-1_amd64.deb";
      sha256 = "0ebc144d662e3197982d1bf3a7b8b35ca845e54c68811de0328b1f0d7c67585c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/db5.3/libdb5.3t64_5.3.28+dfsg2-9_amd64.deb";
      sha256 = "18d02510ee78b67e4504ba050176797a200ff24214a7cd318082ab60ad7bf3fc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/pam/libpam0g_1.7.0-5_amd64.deb";
      sha256 = "4f5bde27d8df2de6ea8990319b42d9974f56a3ba9907ce7296fd0f8964fc9fb1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/pam/libpam-modules-bin_1.7.0-5_amd64.deb";
      sha256 = "cc72066d008444317738e8e931d6131b301466b4e2dd5ef5baa75fb1a45d61a7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/pam/libpam-modules_1.7.0-5_amd64.deb";
      sha256 = "9679ade117f8775ac0471f48a92652ab8e8dcda4e2ff06de75158cded9cfd83c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/pam/libpam-runtime_1.7.0-5_all.deb";
      sha256 = "b02792c9ed6174db695a653b95ef3629fdac3a73ba1eff1754ab161b5711bfbf";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/s/shadow/login.defs_4.17.5-0+deb13u1_all.deb";
      sha256 = "3fb067d6e9491eb88024ed12f2356394c1ae60e6da50291830ec9bccb28bd798";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/login_4.16.0-2+really2.41.5-0+deb13u1_amd64.deb";
      sha256 = "8fc5869532a73d577c4abb5ed917e048bbd72148702ea1dcadd3817064f3e887";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/libblkid1_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "81535f3c2c0efc732965907c8749103a0a26377c761622c9ce39b4c92dcde52f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/libmount1_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "6d00f45f2e80e078e906e3eedecd3ba6913e39fef49bff361ee583f17f00ec05";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/libsmartcols1_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "d96bac9c8805685f2734885098a214b82950da6ebb182c27a6b7a124a0323392";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/mount_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "eb70a615114ac40123768beb20e302554d5cb7edb33290be7e418ebe1075c878";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ncurses/ncurses-base_6.5+20250216-2_all.deb";
      sha256 = "190e775260a38973c415a36ae99f33ad1b37ea6ca99929d7c5d53843fc23e914";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ncurses/ncurses-bin_6.5+20250216-2_amd64.deb";
      sha256 = "40a525f4761e9ed4b8adcd1783cb9a6467ff8008215ae99b3597825bdefc61e4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/perl/perl-base_5.40.1-6+deb13u1_amd64.deb";
      sha256 = "b795464137a0f4d443fc9284f4b93e883fb83883cb533adf300ac660807a352a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/sed/sed_4.9-2+deb13u1_amd64.deb";
      sha256 = "7071270ed4f6adda55bc4f926347fb847bacaffbdee3dff917bc6006ed7e3775";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/sysvinit/sysvinit-utils_3.14-4_amd64.deb";
      sha256 = "c7e957360dff89675b491e501b00047cf750695178cabab167c92fc260d358ec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/sqlite3/libsqlite3-0_3.46.1-7+deb13u2_amd64.deb";
      sha256 = "0a459adaffd901109f7811ab65f58e7a957b4907d05539cf3d1184efdcde0468";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/liblastlog2-2_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "abb76aecbf51479e6e193873dfddaa1b88667dc0b1db82a11286a67550ba1557";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/libudev1_257.13-1~deb13u1_amd64.deb";
      sha256 = "5d41c284f5a93b05bc7d648b61a02dd2bb9ff05b2261ad1a8b7d96044a0cfa88";
      name = "libudev1_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/libuuid1_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "c1bf4c4c3ff48c57fabf93307dfb56996b60cfa33927afc4158b5db36fb2721e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/util-linux_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "7d5b1176cc3d8cc6b290b3ec17af458f362d9200845f30da22057a8198744430";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/nettle/libnettle8t64_3.10.1-1_amd64.deb";
      sha256 = "1b03d4a9cd9c8143ba50fe6396f36937e901a317d492d179f4596862c1731cfe";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/nettle/libhogweed6t64_3.10.1-1_amd64.deb";
      sha256 = "b059ed155115ac09da295322de48ee1ed58ef5fa45edcc9e12ff0e94636ef25f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/rust-sequoia-sqv/sqv_1.3.0-3+b2_amd64.deb";
      sha256 = "97760aa17acceee0cace13d9edbed781d891b43e0dec0d6ddc4bd5e4c3ac65aa";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/x/xxhash/libxxhash0_0.8.3-2_amd64.deb";
      sha256 = "81da7064d56fc044f5db4bb3c1e80ff50a4986dcbbf80d958eeca565b44c157f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/l/lz4/liblz4-1_1.10.0-4_amd64.deb";
      sha256 = "c31ec4c7c82755a38b2f3fe066fc0c5518cc91a601a268fbcd19bdacb1f22e1e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gcc-14/libstdc++6_14.2.0-19_amd64.deb";
      sha256 = "ab1fa05837aa7a92aae748fd07a18a35f7d18bb4a71c4724fe2bbf0e32089de0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/apt/libapt-pkg7.0_3.0.4_amd64.deb";
      sha256 = "577eb8f489de419290102364892dbd13ca256297b61f96d61b114fd4ac18be41";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/debian-archive-keyring/debian-archive-keyring_2025.1_all.deb";
      sha256 = "9ea7778e443144ca490668737a8ab22dd3e748bb99e805e22ec055abeb3c7fac";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libseccomp/libseccomp2_2.6.0-2_amd64.deb";
      sha256 = "89d5138e05fb6a86b9afd8b54dc0fb4b14f4c27c05e6c5f767c2132bdf808531";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/apt/apt_3.0.4_amd64.deb";
      sha256 = "15c2030e0fb46580af4f1b4cc303f4bd26da781b004e99763bc9eff7cf8e19b8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/o/openssl/openssl_3.5.10-1~deb13u1_amd64.deb";
      sha256 = "e525d011b6f9911b831260b9204e421c0fc1c3bf007b0070d4928ee7f7f4b890";
      name = "openssl_3.5.10-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/ca-certificates/ca-certificates_20250419+deb13u1_all.deb";
      sha256 = "c10585ac22c7f617a73d394eea29ba71d0356f350ae973b19043d1b017f80f54";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/libdbus-1-3_1.16.6-0+deb13u1_amd64.deb";
      sha256 = "d31c57efd9f75dbc86732f016ef7fb244edd9d0908186aaeddc7b6fb9109ff99";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/dbus-bin_1.16.6-0+deb13u1_amd64.deb";
      sha256 = "749af5481ce26326b6b5febd5d43c2cbeafbe2a989f069e1dffa374863dd215f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/dbus-session-bus-common_1.16.6-0+deb13u1_all.deb";
      sha256 = "4c4226e33b3b1b9270fe7ee9493d4f5673bf2c6c484e9527417302ad52ee6a88";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/apparmor/libapparmor1_4.1.0-1_amd64.deb";
      sha256 = "4158976c77038b93021967f425b4cc505df18c4f5e3f444732399e7ed4af4419";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/e/expat/libexpat1_2.9.0-1~deb13u1_amd64.deb";
      sha256 = "feff874772cae904ae4d24e917b35664952bec4b4ae9100a4edda5a7fa746832";
      name = "libexpat1_2.9.0-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/dbus-daemon_1.16.6-0+deb13u1_amd64.deb";
      sha256 = "37b0bb08391522f51e9fa335eba0a006cccf23798ec87a779c19ebcb7cef25a2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libb/libbsd/libbsd0_0.12.2-2_amd64.deb";
      sha256 = "e5a85986fa6bec3307ab1bc860736b478b331882bc45e17675a7bdf88eecb43a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libsemanage/libsemanage-common_3.8.1-1_all.deb";
      sha256 = "65375d886749c236bd1da4d9990b7c2469d2fe66019a28e5614f6814376d3dcb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libsepol/libsepol2_3.8.1-1_amd64.deb";
      sha256 = "3595d2d3a6d24695e7953f4f00cdfe6974c9242d9a8dfee8998e77fbf7b2ba09";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libsemanage/libsemanage2_3.8.1-1_amd64.deb";
      sha256 = "f97da7505d17ad3bdd8fc56302256df7e158e5e0d8b02cb766654199cbc406a9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/s/shadow/passwd_4.17.5-0+deb13u1_amd64.deb";
      sha256 = "35deae8ce611c865bc9fc88120d9e4eaa93e001324a1db8403adfec280ce693b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/a/adduser/adduser_3.152_all.deb";
      sha256 = "e50984d2e1ef6300e3fd51303839842189a077b10cb5cadff1923df10c61c493";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/dbus-system-bus-common_1.16.6-0+deb13u1_all.deb";
      sha256 = "015d0f220a5e4592e53026b0ffc3e5fd74e2a9297b99ff971dce4f295918ddd6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/d/dbus/dbus_1.16.6-0+deb13u1_amd64.deb";
      sha256 = "52a555806e87c876f4a29918e3cb10e57b245b7b15a4712ec62250a0567096fd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/fakeroot/libfakeroot_1.37.1.1-1_amd64.deb";
      sha256 = "9fe004890f90884c23c24c4fb7eaf5afd55b0b79f3bc05c498a9f54191098a81";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/fakeroot/fakeroot_1.37.1.1-1_amd64.deb";
      sha256 = "df17a351eaac7168ac56c197abf0d015ae34fc9dbba0c1d507a76409034311de";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/e/elfutils/libelf1t64_0.192-4_amd64.deb";
      sha256 = "94497b7e17b6f574a0605b380d454e20d3f01a9c63b70c2a2263f679d30053e1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libb/libbpf/libbpf1_1.5.0-3_amd64.deb";
      sha256 = "04c96ead3024888d80d08c8d08cc8cf4589f4614627acc69519f87ffb5adc1c2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libm/libmnl/libmnl0_1.0.5-3_amd64.deb";
      sha256 = "4ec9c1096e0b954e3bdb03a62314ee7f49999045d3d55be3e4ded520ffc9baf5";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/k/krb5/libkrb5support0_1.21.3-5+deb13u2_amd64.deb";
      sha256 = "b4e2515f3d5ebda994498cee895d7ba3942ac9182570087acbd1638df2b8acf4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/e/e2fsprogs/libcom-err2_1.47.2-3+b12_amd64.deb";
      sha256 = "bd43e020b8fed399db3eebf098111f10fba4c436fff99ccad72cc7e27c9764ec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/k/krb5/libk5crypto3_1.21.3-5+deb13u2_amd64.deb";
      sha256 = "782e113c8186a413b422ff2bf989874f9a5496002fd6f0ca05bd136eaca4b8b3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/k/keyutils/libkeyutils1_1.6.3-6_amd64.deb";
      sha256 = "0b11ad17be0300b63ad4eeb4c6450fed24d34b7b740f23e5363dcb29ee6d5eba";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/k/krb5/libkrb5-3_1.21.3-5+deb13u2_amd64.deb";
      sha256 = "cf58784dc2160fbab7968edbfa8a789c7149b5c81ae2e8300286f98763c4d92d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/k/krb5/libgssapi-krb5-2_1.21.3-5+deb13u2_amd64.deb";
      sha256 = "92e4d11b61d702ae5bcb4293c9af69625ea1cd62aac0d87db9b0344217d749be";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libt/libtirpc/libtirpc-common_1.3.6+ds-1_all.deb";
      sha256 = "300f582e2c9151a8d329568c705cadc76252c417147312fe331c4560d2c7a6c3";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libt/libtirpc/libtirpc3t64_1.3.6+ds-1_amd64.deb";
      sha256 = "ef4536c09bf5063554310e22d586ae90990100ba66d2fe7c35660e9e658913b6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/iptables/libxtables12_1.8.11-2_amd64.deb";
      sha256 = "4de5aa59faef5e98d6ba9f5f521a915be5641f224f597862f8d29e8319e8db16";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libc/libcap2/libcap2-bin_2.75-10+deb13u1+b3_amd64.deb";
      sha256 = "6404b8ee315ce3eb8e273981650e419ff0e91aed5213d4975a6895f98944ea80";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/iproute2/iproute2_6.15.0-1_amd64.deb";
      sha256 = "7b2dcade4a83ded723fcab21c5a53c47f29352c9c5e1661a089a1e481b3fb48a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/k/kmod/libkmod2_34.2-2_amd64.deb";
      sha256 = "ee6c50ebac79aa9795e8bf9aa01d94c99984d09d22598c66be0f8ba917b62179";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/k/kmod/kmod_34.2-2_amd64.deb";
      sha256 = "d56f9311beb17cd15447d11d91fd4de94d23a47d4619e8806b1b807b40c72e53";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/l/lsb/lsb-base_11.6_all.deb";
      sha256 = "f8bedd167280e76636df3a1bc023cd2906d458916c1af4c1d7912c5b971fc642";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libe/libedit/libedit2_3.1-20250104-1_amd64.deb";
      sha256 = "b002ea172b9c1e34a67bc497c523c67bb74c3f0a4e98113cb083990a1f1d3bfe";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libc/libcbor/libcbor0.10_0.10.2-2_amd64.deb";
      sha256 = "2457686e375dcb7567ba01da6638a0711e2a55725d084d65de44dd11bb1f52e2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libf/libfido2/libfido2-1_1.15.0-1+b1_amd64.deb";
      sha256 = "094fc0fe20c652be848ab2a8b3793eb03bc4327140ebd232145356352004e6c0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/o/openssh/openssh-client_10.0p1-7+deb13u4_amd64.deb";
      sha256 = "8fff343654f86c3b3266f94cd338c7b4da2e386da029327815118ea00bce03b9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/o/openssh/openssh-sftp-server_10.0p1-7+deb13u4_amd64.deb";
      sha256 = "28a82485438fafc8d6a7552ab61cac827338c16f39e3790d6ebcc146d452e542";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ncurses/libncursesw6_6.5+20250216-2_amd64.deb";
      sha256 = "47baa2e11579583654583a066b69bd5a5d2f22423081f707ed6c0c3ba6d538b7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/procps/libproc2-0_4.0.4-9_amd64.deb";
      sha256 = "c9d61caab1b2ddfc3f17edb95be31b9809fcb2daf27d853dff615bc4ebd08b4b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/procps/procps_4.0.4-9_amd64.deb";
      sha256 = "4db90bb6776772fc52585d6b1fbfc52ec2a85480e1b4363b743fbb2ffa2a5375";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libt/libtext-charwidth-perl/libtext-charwidth-perl_0.04-11+b4_amd64.deb";
      sha256 = "3a1d44df306e0252e8a16df07eba457bc9f2ef736ee890a1c35ffdfd548eafa0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libt/libtext-wrapi18n-perl/libtext-wrapi18n-perl_0.06-10_all.deb";
      sha256 = "17f98c7c09af8ac3bdbfd5a5dad32f3f51c71b02cdfc411366f49092a395de85";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/sensible-utils/sensible-utils_0.0.25_all.deb";
      sha256 = "873a9b73c3478cc3148cdbf5cc2084949a0a8e4fa16131d1cbc895d2f1f3470e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/ucf/ucf_3.0052_all.deb";
      sha256 = "ab5a6d5a621ad07034ce29d0c2587e6e267ecd2975458b2c8a7d0ada77dcb95b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/dh-runit/runit-helper_2.16.4_all.deb";
      sha256 = "8a5866d3036a1645a1cff2bfe7dcf5b62e8d2c30ec31a115d4ccd2486645a54e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/libsystemd-shared_257.13-1~deb13u1_amd64.deb";
      sha256 = "2d349824e57f88507e2a33360610d8afc143a4ad5e80ee4bf8f37b826d6f37f9";
      name = "libsystemd-shared_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/systemd_257.13-1~deb13u1_amd64.deb";
      sha256 = "ee81302a1d5b7434762b6e784a572854d4b6cf6235e33e2d104ad4e1cae71ab4";
      name = "systemd_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/t/tcp-wrappers/libwrap0_7.6.q-36_amd64.deb";
      sha256 = "cde12afa15d6b1556c5e0564d22edf3b99e6b8fa94c59ccd8b8eebbb62dc19ec";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/w/wtmpdb/libwtmpdb0_0.73.0-3+deb13u1_amd64.deb";
      sha256 = "8d6bc1c961d734da58b2d4c35b0a3cd6ad2fe81655bd982c655a97c2255b1c9b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/o/openssh/openssh-server_10.0p1-7+deb13u4_amd64.deb";
      sha256 = "b4a02524fd2be375624d917ee8102a16567e9e8dd786b41c35e22360cdd37f9d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gcc-14/libatomic1_14.2.0-19_amd64.deb";
      sha256 = "212b399aae2f7299203d261a57e49372e09565a9a5ea971905f94a3960366c05";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libf/libffi/libffi8_3.4.8-2_amd64.deb";
      sha256 = "0ebdc340de33333639c3c63874cd4b15ac2e83dfa1ef3053b7eefaf4919f4f68";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/glib2.0/libglib2.0-0t64_2.84.4-3~deb13u5_amd64.deb";
      sha256 = "e2baf92c57d1db1753e5781a61450d9a01e7833c7bd2dfe87776a6811c11ecc2";
      name = "libglib2.0-0t64_2.84.4-3deb13u5_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/numactl/libnuma1_2.0.19-1_amd64.deb";
      sha256 = "e578583f73f8208564e5035b18aa729c441fc7ecb389c666923552e123f4d655";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libu/liburing/liburing2_2.9-1_amd64.deb";
      sha256 = "4b589c00c7a51172aace2cb2fb3d3ff32daf86c644023126dcfcaa840cc941ea";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/q/qemu/qemu-guest-agent_10.0.13+ds-0+deb13u1_amd64.deb";
      sha256 = "7d7d6be6a52d6ea21eabdb78f686e4bb886f933171d33f5f3cf3cf2390343abd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/socat/socat_1.8.0.3-1+deb13u1_amd64.deb";
      sha256 = "c87c1e6eccc6d5828138dda794d28a7f283fe4e4010074fffbe4dc8354eef08d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/s/sudo/sudo_1.9.16p2-3+deb13u9_amd64.deb";
      sha256 = "890f4df01c8d753988a4a11a950a34f7e8537e5406605b5451f6293efa4f94af";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/systemd-sysv_257.13-1~deb13u1_amd64.deb";
      sha256 = "3bed48042b6e40f8a3c439e79b4a4ed6a12102eb3ab66123dc43aa18f0416729";
      name = "systemd-sysv_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/t/tzdata/tzdata_2026f-0+deb13u1_all.deb";
      sha256 = "2c1c561091402883430d0d47c57a3c0aa00b44afc8a6239265065a87211a5c11";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/systemd/udev_257.13-1~deb13u1_amd64.deb";
      sha256 = "a9d751b4d73a489120ef68a21caedf0b58fba80598fb22a17f85060f308bfe7e";
      name = "udev_257.13-1deb13u1_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/util-linux-extra_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "b5d0492ee97c7f3f79178973f2518af631669d5ad84ff7e539ec6bfe6f0bd700";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/bash-completion/bash-completion_2.16.0-7_all.deb";
      sha256 = "e94b49cbfeccbf620effb20f4e9968bbbe6a5acbe0a5d7140ba394249060464a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/util-linux/bsdextrautils_2.41.5-0+deb13u1_amd64.deb";
      sha256 = "bf9888552d2f5dac61a3d434252af30a7619bfad1152d2a3c73bcf4b3be74526";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/bzip2/bzip2_1.0.8-6_amd64.deb";
      sha256 = "6b5fbe71f0fc41e85919bc4b3c514e6c47577c5005dbf1f5af6e4a49cc221aab";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/b/brotli/libbrotli1_1.1.0-2+deb13u1_amd64.deb";
      sha256 = "db46824c60fee46aff3cc0be3e5f736bc606cae669b1fb17516a41e8073251a9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libu/libunistring/libunistring5_1.3-2_amd64.deb";
      sha256 = "6dd3490bef06ea1096f32d10766b7e016cf579bfae8451d1b7df15ce05b8aa46";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libi/libidn2/libidn2-0_2.3.8-2_amd64.deb";
      sha256 = "90b039bcdc4578f8e1c4935adf8dbb525e36a164deefdbbb8c45bac347d48278";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/cyrus-sasl2/libsasl2-modules-db_2.1.28+dfsg1-9_amd64.deb";
      sha256 = "a5c38659fbd62c33c6d9bfa2be43e75a572d1818531aad32dd74d0a58cc4bd19";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/cyrus-sasl2/libsasl2-2_2.1.28+dfsg1-9_amd64.deb";
      sha256 = "66e49d7ae026811b49a0050f18b0325960a2625ffd1ff60d91b7844a815fa9d2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/o/openldap/libldap2_2.6.10+dfsg-1_amd64.deb";
      sha256 = "60069e4a550ca890113fa89d3001417781b18e146ec5d637d31e368dec9909bd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/nghttp2/libnghttp2-14_1.64.0-1.1+deb13u2_amd64.deb";
      sha256 = "a5c10b427f9dc625754a9f323b07f2a76932a10161888e6e040c8f9448c13f05";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/nghttp3/libnghttp3-9_1.8.0-1_amd64.deb";
      sha256 = "388e4c33b72829cbf0d098afdc8539fa5ba7458eddb077f5538fdb4d5538716b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libp/libpsl/libpsl5t64_0.21.2-1.1+b1_amd64.deb";
      sha256 = "59d42bb1f9ebc0d1776fe616efb08a7a8568b05982e00f70b03c63863db768ab";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/p11-kit/libp11-kit0_0.25.5-3_amd64.deb";
      sha256 = "784bf2063e166c8bc851a32623b74ebd85c499043a9d57c5bbd64fa63447f45a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libt/libtasn1-6/libtasn1-6_4.20.0-2+deb13u1_amd64.deb";
      sha256 = "23fec6e06583ce2bad9b2c04c9b485e90440e259b1abf8677cd80d3ce60831ad";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gnutls28/libgnutls30t64_3.8.9-3+deb13u4_amd64.deb";
      sha256 = "18a8bdfd91c7e3bcb01719d55a2b56849c7160b34f1f52b1c4fdfdd41bf1352b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/rtmpdump/librtmp1_2.4+20151223.gitfa8646d.1-2+b5_amd64.deb";
      sha256 = "93baa2004cbe6c8721b9e81beed078612540aef120970b4751305c51c6697368";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libs/libssh2/libssh2-1t64_1.11.1-1+deb13u2_amd64.deb";
      sha256 = "dbb1024c192d4d292b7cfa902b96076cfe81b56a5eed4fb28da36e8bf543e49a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/curl/libcurl4t64_8.14.1-2+deb13u7_amd64.deb";
      sha256 = "4f89bd3e7a33bbd8f7422817a8a8e2233c9e194fda9c331e33bf98705f525bfc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/curl/curl_8.14.1-2+deb13u7_amd64.deb";
      sha256 = "135636bd8b713c582d33e50ec4e36ea55cc3c5da3f12bbeb6b87d2bcbd3a0649";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/rust-fd-find/fd-find_10.2.0-1+b5_amd64.deb";
      sha256 = "1554c6892db7be10d4c6bdbf19f7ad4172826a1b6d01e5cc537b81d6b02db4d1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/file/libmagic-mgc_5.46-5_amd64.deb";
      sha256 = "1368da7c4c7dd10fb2f9ee3ed8a70801650c0c1d249a4076af15e2ddfbb14b46";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/file/libmagic1t64_5.46-5_amd64.deb";
      sha256 = "53f653873216b135570b42c423ea93825c008ac464780b4578e80ee424237a4e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/f/file/file_5.46-5_amd64.deb";
      sha256 = "5b980b02a7d91aab9cb50c65ac7e059678a36d36ed626ec52506442f4501a1a7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gettext/gettext-base_0.23.1-2_amd64.deb";
      sha256 = "1a3dfadd661520ff01d379fd89cd0d49972a5a775d490609f1712134ee3d62ca";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ngtcp2/libngtcp2-16_1.11.0-1+deb13u1_amd64.deb";
      sha256 = "627eec81ebbd48c4e6091f5cd9dc5070b792b7075000eed60ab08c7daa961caf";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ngtcp2/libngtcp2-crypto-gnutls8_1.11.0-1+deb13u1_amd64.deb";
      sha256 = "2a7f109c0c4db6a800e4661c5e5e34e1f1f83c8162482276183d1ada9da7c96c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/c/curl/libcurl3t64-gnutls_8.14.1-2+deb13u7_amd64.deb";
      sha256 = "9475c591b338b81859ee6d06bf2a9fbb01b52f184c235afa7f6e7f1652136e55";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/perl/perl-modules-5.40_5.40.1-6+deb13u1_all.deb";
      sha256 = "4c46cdd8f3135aa1c95f07e817f8e5d9be590687441ac1c27e3a8c49400f35ce";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gdbm/libgdbm6t64_1.24-2_amd64.deb";
      sha256 = "e7b42c68c391e278733adb3c1efdacd24d660862bd7bac0efbc10a91e5696dfc";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/gdbm/libgdbm-compat4t64_1.24-2_amd64.deb";
      sha256 = "2cbd43cf2dfbf57ff48188b5d79d29cf7ea8f0dedaa61ab0bcc02eceff50ea01";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/perl/libperl5.40_5.40.1-6+deb13u1_amd64.deb";
      sha256 = "e44777ff47ad248d1debd57e1f96ab5e89061a341008ae39880ba3b5fc15f273";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/perl/perl_5.40.1-6+deb13u1_amd64.deb";
      sha256 = "ef145c247787d6f40dcdefd5b417502484827cde0d555998c17fd5b27ec1e1dd";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libe/liberror-perl/liberror-perl_0.17030-1_all.deb";
      sha256 = "06110a972bdc52f6c6d6615dddbe97f836c61d0e36c685ef4107c2eaa81f871f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/git/git-man_2.47.3-0+deb13u1_all.deb";
      sha256 = "b58306b60e1dff920e1e18bc7e1e499f2ef75184190ab3d98657b165969bf7c9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/git/git_2.47.3-0+deb13u1_amd64.deb";
      sha256 = "3e35662fd5c46add561703e54031a1d8ad9df45811927689f0a51122b13be722";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/g/git-lfs/git-lfs_3.6.1-1+deb13u1_amd64.deb";
      sha256 = "fcb3e7a6c042e70fc541d05b163c88fffd3364d509c961e83dec881e7cda5bca";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libo/libonig/libonig5_6.9.9-1+b1_amd64.deb";
      sha256 = "3abee130696244050500bcc7870e3b4cb82ddd87149ece3fd55010c3d4e1d18c";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/j/jq/libjq1_1.7.1-6+deb13u4_amd64.deb";
      sha256 = "70bb2cbd66d5ada4349067ae9f61d0560b3b359d4203f2c051ca5773153ae0ba";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/j/jq/jq_1.7.1-6+deb13u4_amd64.deb";
      sha256 = "7350392f700e20e46b7ae174a57f54e4ea106dd559753646d629b4e618bf2bff";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/l/less/less_668-1_amd64.deb";
      sha256 = "ba3c216e68298a2d375d4e386baa935e245f0f23ddb74502b12582f8de061d4f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/l/lsof/liblsof0_4.99.4+dfsg-2_amd64.deb";
      sha256 = "9d21722d696fb8c7fd92f389ab84f0919455c77ea736c6f43d8e98b6751cca5a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/l/lsof/lsof_4.99.4+dfsg-2_amd64.deb";
      sha256 = "76ca9b82da6d5dabd66609937675768a593c20c5e544171a2d9544060a1780b7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/ncurses/ncurses-term_6.5+20250216-2_all.deb";
      sha256 = "bd6104ab13bd008b4bd5aaf8740fd9f5168ca5199a72fe1c3e984fe49286fbb6";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/netcat-openbsd/netcat-openbsd_1.229-1_amd64.deb";
      sha256 = "d24b18012d4567e9b8fce551293a2373c2bfea5373d012d7f7e81bf5bf17b13e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/patch/patch_2.8-2+deb13u1_amd64.deb";
      sha256 = "1161166bbb69f0a95ceae88bd98dac4844091aef3b0b59ba33a956c526c460c5";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/psmisc/psmisc_23.7-2_amd64.deb";
      sha256 = "19e772bca5ad0b28620229fe4f91383044c5c6322c7c50ae46da1c60d73d9960";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3.13/libpython3.13-minimal_3.13.5-2+deb13u5_amd64.deb";
      sha256 = "a4aa6a9a8c77f87bfe545e1d14ec42c001d189ace90e3aa75deec882b39dee49";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3.13/python3.13-minimal_3.13.5-2+deb13u5_amd64.deb";
      sha256 = "c1fda9e7b1bf15b2fa75a238d8a8710e142fe14c722fc650c5fc614f078c9073";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/m/media-types/media-types_13.0.0_all.deb";
      sha256 = "0788e4b0b72db1bcf74a19cb24c3511e7770ad0b341f0f30e361701c3072f53e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/n/netbase/netbase_6.5_all.deb";
      sha256 = "76bafa92947ebd37b0a6f9ec6570412041f56edebc1c66d323731216d318471e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/readline/readline-common_8.2-6_all.deb";
      sha256 = "f77e8aa0bf0de618f11cb0b21658a4ed60f177d63b3cf26d7fc3706b6d0eaaa9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/readline/libreadline8t64_8.2-6_amd64.deb";
      sha256 = "eeadf2b5e755c9f183883feea2d9b5b28560284275d5f54d3e55d0923b1d0967";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3.13/libpython3.13-stdlib_3.13.5-2+deb13u5_amd64.deb";
      sha256 = "db161322a3481d2c0c3b9a3b9a03c3ab0e2b1718f54b88755fb4a3f939165b84";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3.13/python3.13_3.13.5-2+deb13u5_amd64.deb";
      sha256 = "460c1fd72845516ac3ce9d1686916f3ab2e4c86f8a9746e14d26243a47e2b98d";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3-defaults/libpython3-stdlib_3.13.5-1_amd64.deb";
      sha256 = "7e142ed64a81ccdd39714f213467bd365736ef341adb2be11be981f638b9175f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3-defaults/python3-minimal_3.13.5-1_amd64.deb";
      sha256 = "a5d2371bebf3689f676e3f3bae800371bcc4392a8a51269e23d528249b399615";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3-defaults/python3_3.13.5-1_amd64.deb";
      sha256 = "c1388174dc7140e6c19a6dd39f8a0dcb38a835cd66c65644e0dded43d5223cb0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python-pip/python3-pip-whl_25.1.1+dfsg-1_all.deb";
      sha256 = "e65351935aa4af2b10ae2abb5744f5059e9abad51aea6cd0cb825702010763f7";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/setuptools/python3-setuptools-whl_78.1.1-0.1_all.deb";
      sha256 = "0caf134e73ab90ffeaa5ce2529d73ea7d48078b2a9251ed9d1b7b514a61e9483";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3.13/python3.13-venv_3.13.5-2+deb13u5_amd64.deb";
      sha256 = "b079db533ff9d9d11585d06c3b2a5c034d01453a1e915502ffece42fb0ce4a3f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/python3-defaults/python3-venv_3.13.5-1_amd64.deb";
      sha256 = "744ea5038e645ed22299e1bca47f76169b5665dd640df3492bdd1e21eba6cb76";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/rust-ripgrep/ripgrep_14.1.1-1+b4_amd64.deb";
      sha256 = "7e0c32510c264c31335fe3b9ae37ab76dcd22f7d1627a0a08518a5bf28b17ac2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/p/popt/libpopt0_1.19+dfsg-2_amd64.deb";
      sha256 = "07f649b706852af937654295697dcfc7858f3295718ec18681dce1704663e4f2";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/r/rsync/rsync_3.5.0+ds1-0+deb13u2_amd64.deb";
      sha256 = "ae4136280d73f307f0908d9aa8e0f05d94b9ad8c35124ba9b83cb994c2f337e8";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/s/sqlite3/sqlite3_3.46.1-7+deb13u2_amd64.deb";
      sha256 = "877b00bd5ab6a3792fdffebd4aeebe0b8178df3c21f0e06f6a3c5186f7a799d9";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/t/tree/tree_2.2.1-1_amd64.deb";
      sha256 = "123f5e15790fee551c52f56bb930e3eadd77f74af0819c8bec243e26521e98f5";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/u/unzip/unzip_6.0-29+deb13u1_amd64.deb";
      sha256 = "fc11f8736bdec6fc46a6864f75bce0c8206a790df37dbcab5ddb25b1bf0f58f0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/v/vim/vim-common_9.1.1230-2+deb13u2_all.deb";
      sha256 = "39b504410e89a36cdca9f0c6b351c43f3b36d04f4c91122c5b186b6b05b0ecff";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/v/vim/vim-tiny_9.1.1230-2+deb13u2_amd64.deb";
      sha256 = "ddf2d4e1e4dbb915619b116930ed34fdc9e78650ab5c512a101f4106cdc25489";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/w/wget/wget_1.25.0-2_amd64.deb";
      sha256 = "5649cad63c781b2dcf5a7b87d70b3bf789291cd0d6bcabc4d521211f94980683";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/x/xz-utils/xz-utils_5.8.1-1+deb13u2_amd64.deb";
      sha256 = "66b060ef2f09722c947ba019da5e9a63f6bac9d7bf90b32339a72c0390acc53f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/z/zip/zip_3.0-15+deb13u1_amd64.deb";
      sha256 = "35b7ee1f2afbced2c356d5f7486ff5a05a961628fe7c7f08c582b6b2843e6489";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/libz/libzstd/zstd_1.5.7+dfsg-1+deb13u1_amd64.deb";
      sha256 = "eec2690bbe69b317ae9adda028e87e44b60e11b39aeca44b83e325a765cc4a0a";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/r/runc/runc_1.1.15+ds1-2+deb13u1_amd64.deb";
      sha256 = "011a9400344c6412f8fbb9184c03fd7051faa45612de0d9cfc907ec8a1a20005";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian-security/20261225T143819Z/pool/updates/main/c/containerd/containerd_1.7.24~ds1-6+deb13u2_amd64.deb";
      sha256 = "34894d09ad2905608dc1a49273d2fb2ef426882f7c68356731c922cd6784f715";
      name = "containerd_1.7.24ds1-6+deb13u2_amd64.deb";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/iptables/libip4tc2_1.8.11-2_amd64.deb";
      sha256 = "762e4d9c7f86b3fdaefee2baf61ce40073d46d7602651433f2cb7a5eabfb47b4";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/iptables/libip6tc2_1.8.11-2_amd64.deb";
      sha256 = "d5ecaad5595dc88d08f317997beb53a4906c45ea79ee14ec89103f72573e3f99";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libn/libnfnetlink/libnfnetlink0_1.0.2-3_amd64.deb";
      sha256 = "5e4c3c40a04ffdb4139e4bef1136585e151a8eb8c71efa6c7250b636b3c0d1b1";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libn/libnetfilter-conntrack/libnetfilter-conntrack3_1.1.0-1_amd64.deb";
      sha256 = "ffbac5d06fbe432d5171f2eb5b2504968377f27be133f72c81e71250a9957506";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/libn/libnftnl/libnftnl11_1.2.9-1_amd64.deb";
      sha256 = "1b3eae46bfb9c6ab44e404797fb45278045f926d73974a84097ad47a3e27d983";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/i/iptables/iptables_1.8.11-2_amd64.deb";
      sha256 = "95ba166bb68a76ca1513196dd59d91e3c33b2096884c6de80406f302b18a030e";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/t/tini/tini_0.19.0-3+b8_amd64.deb";
      sha256 = "a443b12107331f67836a64cb6efe1dd92d2765e15568eb4567dccb409a8cd2a0";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/docker.io/docker.io_26.1.5+dfsg1-9+deb13u1+b1_amd64.deb";
      sha256 = "53ae1a99f15113f0a0d2226808ec0d24ee31b3b87b87ab8ec35be09a1a2ee13b";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/docker.io/docker-cli_26.1.5+dfsg1-9+deb13u1+b1_amd64.deb";
      sha256 = "596647bc4ffaaaf2e2321116b8a10f6a6086ada797c17a7117798cb391a72776";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/docker-buildx/docker-buildx_0.13.1+ds1-3_amd64.deb";
      sha256 = "fcf8c48204d1603c8f209451d7827eb91bf30759578baf7704e9e1a87e5f1d7f";
    })

  ]

  [

    (fetchurl {
      url = "https://snapshot.debian.org/archive/debian/20261225T143819Z/pool/main/d/docker-compose/docker-compose_2.26.1-4_amd64.deb";
      sha256 = "47681197cb2b1ab88206b42a1a92fc75f50d9530a6322d03494a473eed0408ea";
    })

  ]

]
