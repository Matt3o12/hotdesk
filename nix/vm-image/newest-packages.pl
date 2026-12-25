# Combines package indexes of several archives, given as pairs of a path below the common address and a file. Of
# each package, only the newest version stays: the archive with security updates still has older ones than the
# last stable release.
use strict;
use warnings;
use Dpkg::Control;
use Dpkg::Version;

my %newest;
while (my ($archive, $file) = splice(@ARGV, 0, 2)) {
    open(my $index, "-|", "xz", "-dc", $file) or die;
    while (1) {
        my $package = Dpkg::Control->new(type => CTRL_INFO_PKG);
        last unless $package->parse($index, $file);
        my $name = $package->{Package};
        my $known = $newest{$name};
        next if $known && version_compare($known->{Version}, $package->{Version}) >= 0;
        $package->{Filename} = "$archive/$package->{Filename}";
        $newest{$name} = $package;
    }
    close($index) or die "cannot read $file";
}
print $newest{$_}, "\n" for sort keys %newest;
