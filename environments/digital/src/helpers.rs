use std::{fs, io, os::unix::fs::PermissionsExt, path::Path};

const RG: &str = r##"#!/usr/bin/perl
# Minimal rg-compatible search used only when native rg is unavailable.
# Honors hidden/.git filtering, globs, context and the tested flag subset.
use strict; use warnings;
my ($files,$hidden,$numbers,$name_mode,$quiet,$invert,$nocase,$smart,$fixed,$word)=(0,0,1,1,0,0,0,0,0,0);
my ($ctx_a,$ctx_b,$ctx_c,$matches_only)=(0,0,0,0);
my (@pat,@globs,@paths);
sub fail { print STDERR "rg: $_[0]\n"; exit 2 }
sub trim { my $s=shift; $s =~ s/^\s+//; $s =~ s/\s+$//; $s }
sub glob_re { my $g=shift; my $r=join '', map { $_ eq '*' ? '.*' : $_ eq '?' ? '.' : quotemeta } split //,$g; qr/^$r$/s }
while (@ARGV) {
  my $a=shift @ARGV;
  if ($a eq '--') { push @paths,@ARGV; last }
  if ($a eq '--files') { $files=1; next }
  if ($a eq '--line-number') { $numbers=1; next }
  if ($a eq '--ignore-case') { $nocase=1; next }
  if ($a eq '--word-regexp') { $word=1; next }
  if ($a eq '--fixed-strings') { $fixed=1; next }
  if ($a eq '--files-with-matches') { $matches_only=1; next }
  if ($a eq '--hidden') { $hidden=1; next }
  if ($a eq '--no-ignore') { next }
  if ($a eq '--smart-case') { $smart=1; next }
  if ($a eq '--quiet') { $quiet=1; next }
  if ($a eq '--no-line-number') { $numbers=0; next }
  if ($a eq '--with-filename') { $name_mode=2; next }
  if ($a eq '--no-filename') { $name_mode=0; next }
  if ($a eq '--invert-match') { $invert=1; next }
  if ($a =~ /^--color/) { next }
  if ($a =~ /^--glob(?:=(.*))?$/) { my $v=defined $1 ? $1 : shift(@ARGV)//fail("missing value for --glob"); push @globs,$v; next }
  if ($a =~ /^--(after-context|before-context|context)(?:=(.*))?$/) {
    my ($n,$v)=($1,defined $2 ? $2 : shift(@ARGV)//fail("missing value for --$1"));
    fail("invalid number for --$n") unless $v =~ /^\d+$/;
    $ctx_a=$v if $n eq 'after-context'; $ctx_b=$v if $n eq 'before-context'; $ctx_c=$v if $n eq 'context'; next
  }
  if ($a eq '-e' || $a =~ /^-e(.+)/) { push @pat, defined $1 ? $1 : shift(@ARGV)//fail("missing value for -e"); next }
  if ($a =~ /^--/) { fail("unsupported option $a") }
  if ($a =~ /^-.+/) {
    my @c=split //,substr($a,1);
    while (@c) { my $c=shift @c;
      if ($c =~ /[niwFlHqvSN]/) {
        $numbers=1 if $c eq 'n'; $nocase=1 if $c eq 'i'; $word=1 if $c eq 'w'; $fixed=1 if $c eq 'F';
        $matches_only=1 if $c eq 'l'; $name_mode=2 if $c eq 'H'; $quiet=1 if $c eq 'q'; $invert=1 if $c eq 'v';
        $smart=1 if $c eq 'S'; $numbers=0 if $c eq 'N';
      } elsif ($c eq 'g' || $c =~ /[CAB]/) {
        my $v=join '',@c; @c=(); $v=shift(@ARGV) unless length $v; fail("missing value for -$c") unless defined $v;
        push @globs,$v if $c eq 'g';
        if ($c =~ /[CAB]/) { fail("invalid number for -$c") unless $v =~ /^\d+$/;
          $ctx_c=$v if $c eq 'C'; $ctx_a=$v if $c eq 'A'; $ctx_b=$v if $c eq 'B'; }
        last
      } else { fail("unsupported option -$c") }
    }
    next;
  }
  if (@pat || $files) { push @paths,$a } else { push @pat,$a }
}
fail("no pattern supplied") unless @pat || $files;
@paths=('.') unless @paths;
sub glob_ok { my ($rel,$base)=@_; return 1 unless @globs; my $pos=0;
  for my $g (@globs) { my $neg=($g =~ s/^!//); $pos=1 unless $neg;
    if ($rel =~ glob_re($g) || $base =~ glob_re($g)) { return $neg ? 0 : 1 } }
  return !$pos;
}
sub files_under { my ($root,$out)=@_; my @q=($root);
  while (@q) { my $p=shift @q;
    if (-f $p) { push @$out, $p; next }
    next unless -d $p;
    opendir(my $dh,$p) or next; my @names=sort grep { $_ ne '.' && $_ ne '..' } readdir($dh); closedir $dh;
    my (@dirs,@files);
    for my $n (@names) {
      if (-d "$p/$n") { next if $n eq '.git' || (!$hidden && $n =~ /^\./); push @dirs,"$p/$n" }
      else { next if !$hidden && $n =~ /^\./; push @files,"$p/$n" }
    }
    push @q,@dirs; push @$out,@files;
  }
}
sub shown { my $p=shift; $p =~ s{^\./}{}; $p =~ s{/+}{/}g; $p =~ s{/$}{}; $p }
my @fileset;
for my $root (@paths) { files_under($root,\@fileset) }
my $pattern=join '|', map { $fixed ? quotemeta($_) : $_ } @pat;
$pattern="\\b(?:$pattern)\\b" if $word;
my $ignore=$nocase || ($smart && !grep { /\p{Upper}/ } @pat);
my $re=eval { qr/(?:$pattern)/i } ? ($ignore ? qr/(?:$pattern)/i : qr/(?:$pattern)/) : do { fail("invalid regular expression $@") };
if ($files) {
  for my $f (@fileset) { my $s=shown($f); my $base=$f; $base =~ s{^.*/}{};
    print "$s\n" if glob_ok($s,$base) }
  exit 0;
}
my $found=0; my $multi=@paths>1 || grep { -d $_ } @paths;
for my $root (@paths) {
  my @fs; files_under($root,\@fs);
  for my $f (@fs) {
    my $s=shown($f); my $base=$f; $base =~ s{^.*/}{};
    next unless glob_ok($s,$base);
    open(my $h,'<:raw',$f) or next; local $/; my $raw=<$h>; close $h; next if index(substr($raw,0,8192),"\0") >= 0;
    my @lines=split /\r?\n/,$raw;
    my @sel=grep { ( ($lines[$_] =~ $re) ? 1 : 0) != $invert } 0..$#lines;
    next unless @sel;
    $found=1; exit 0 if $quiet;
    if ($matches_only) { print "$s\n"; next }
    my $show = ($name_mode==2 || ($name_mode==1 && $multi)) ? 1 : 0;
    my (%emit);
    if ($ctx_a || $ctx_b || $ctx_c) {
      my ($a,$b)=($ctx_a||$ctx_c,$ctx_b||$ctx_c);
      for my $i (@sel) { my $lo=$i-$b; $lo=0 if $lo<0; my $hi=$i+$a; $hi=$#lines if $hi>$#lines;
        $emit{$_}=1 for $lo..$hi }
    } else { $emit{$_}=1 for @sel }
    my %is_sel=map { $_=>1 } @sel; my $prev=-2;
    for my $i (sort {$a<=>$b} keys %emit) {
      print "--\n" if ($ctx_a||$ctx_b||$ctx_c) && $prev>=0 && $i>$prev+1; $prev=$i;
      my $sep=$is_sel{$i} ? ':' : '-';
      my @parts; push @parts,$s if $show; push @parts,$i+1 if $numbers;
      my $pre=@parts ? join($sep,@parts).$sep : '';
      print "$pre$lines[$i]\n";
    }
  }
}
exit($found ? 0 : 1);
"##;

const APPLY_PATCH: &str = r##"#!/usr/bin/perl
# Apply the documented Begin Patch format atomically with unique match checks,
# path validation and CRLF/final-newline preservation; fall back to patch/git
# for ordinary unified diffs. Any ambiguity or malformed hunk leaves files intact.
use strict; use warnings;
sub fail { print STDERR "apply_patch: $_[0]\n"; exit 2 }
sub trim { my $s=shift; $s =~ s/^\s+//; $s =~ s/\s+$//; $s }
sub safe { my $p=shift; fail("invalid path '$p'") if !$p || $p =~ m{^/} || grep { $_ eq '' || $_ eq '.' || $_ eq '..' } split m{/},$p; $p }
sub read_file { my $p=shift; open(my $h,'<:raw',$p) or fail("$p: file does not exist"); local $/; my $t=<$h>; close $h; $t }
sub write_file { my ($p,$lines,$nl,$final)=@_; my $parent=$p; $parent =~ s{/[^/]+$}{}; if ($parent ne '' && !-d $parent) {
    my @parts=split m{/},$parent; my $cur=''; for my $d (@parts) { $cur .= ($cur eq '' ? '' : '/').$d; mkdir $cur unless -d $cur }
  } open(my $h,'>:raw',$p) or fail("$p: cannot write"); print $h join($nl,@$lines); print $h $nl if $final && @$lines; close $h }
my (%files,%endings,%deleted);
sub load_update { my $p=shift; return $files{$p} if exists $files{$p};
  my $text=read_file($p); my $nl=index($text,"\r\n")>=0 ? "\r\n" : "\n";
  my $rest = $nl eq "\r\n" ? $text =~ s/\r\n//gr : $text;
  fail("$p: inconsistent line endings") if $rest =~ /\r/ || ($nl eq "\r\n" && $rest =~ /\n/);
  $endings{$p}=[$nl, $text =~ /\Q$nl\E\z/ ? 1 : 0];
  my @l=split /\Q$nl\E/,$text,-1; pop @l if @l && $l[-1] eq '';
  return $files{$p}=\@l;
}
sub unique { my ($arr,$path,$label)=@_; @$arr or fail("$path: $label did not match"); @$arr > 1 and fail("$path: ambiguous $label at lines ".($arr->[0]+1).", ".($arr->[1]+1)."; include more context"); return $arr->[0] }
sub apply_hunks { my ($content,$hunks,$path)=@_;
  for my $h (@$hunks) { my ($anchors,$old,$new)=@$h; @$old or fail("$path: hunk without removed or context lines");
    my $start=0;
    for my $a (@$anchors) { my @m; for my $i ($start..$#$content) { push @m,$i if trim($content->[$i]) eq $a }
      $start=unique(\@m,$path,"anchor '".substr($a,0,80)."'") }
    my @m; for my $i ($start..$#$content - $#$old) { my $ok=1; for my $j (0..$#$old) { if ($content->[$i+$j] ne $old->[$j]) { $ok=0; last } } push @m,$i if $ok }
    my $at=unique(\@m,$path,"hunk '".substr($old->[0],0,80)."'");
    splice @$content,$at,scalar(@$old),@$new;
  }
}
sub begin_patch { my $data=shift; my @lines=split /\r?\n/,$data;
  shift @lines while @lines && trim($lines[0]) eq ''; pop @lines while @lines && trim($lines[-1]) eq '';
  @lines && trim($lines[0]) eq '*** Begin Patch' or fail("expected *** Begin Patch");
  trim($lines[-1]) eq '*** End Patch' or fail("expected *** End Patch");
  my $i=1;
  while ($i < @lines-1) { my $line=$lines[$i];
    if ($line =~ /^\*\*\* Add File: (.*)$/) { my $p=safe(trim($1)); $i++; my @c;
      while ($i < @lines-1 && $lines[$i] !~ /^\*\*\* /) { $lines[$i] =~ /^\+(.*)$/s or fail("$p: Add File lines must start with +"); push @c,$1; $i++ }
      $files{$p}=\@c; $endings{$p}=["\n",1];
    } elsif ($line =~ /^\*\*\* Delete File: (.*)$/) { my $p=safe(trim($1)); -f $p or fail("$p: file does not exist"); $files{$p}=undef; $deleted{$p}=1; $i++ }
    elsif ($line =~ /^\*\*\* Update File: (.*)$/) { my $p=safe(trim($1)); my $content=load_update($p); defined $content or fail("$p: cannot update deleted file"); $i++;
      my (@hunks,@anchors,@old,@new);
      while ($i < @lines-1) { my $cur=$lines[$i]; last if $cur =~ /^\*\*\* /;
        if ($cur =~ /^@@(.*)$/) { my $rest=$1;
          if (@old || @new) { push @hunks,[\@anchors, [@old],[@new]]; @anchors=(); @old=(); @new=() }
          my $anchor=trim($rest); push @anchors,$anchor if $anchor ne '' && !($anchor =~ /^-/ && $anchor =~ /@@/); $i++; next
        }
        if ($cur =~ /^ (.*)$/s) { push @old,$1; push @new,$1 }
        elsif ($cur =~ /^-(.*)$/s) { push @old,$1 }
        elsif ($cur =~ /^\+(.*)$/s) { push @new,$1 }
        elsif ($cur eq '') { push @old,''; push @new,'' }
        else { fail("$p: unsupported line '$cur'") }
        $i++;
      }
      push @hunks,[\@anchors,\@old,\@new] if @old || @new;
      apply_hunks($content,\@hunks,$p);
    } else { fail("unexpected patch line '$line'") }
  }
  for my $p (keys %files) { if (!defined $files{$p}) { unlink $p if exists $deleted{$p} } else {
      my ($nl,$final)=@{$endings{$p} || ["\n",1]}; write_file($p,$files{$p},$nl,$final) } }
}
my $data;
if (!@ARGV || (@ARGV==1 && $ARGV[0] eq '-')) { local $/; $data=<STDIN>; }
elsif (@ARGV==1 && -f $ARGV[0]) { $data=read_file($ARGV[0]); }
else { fail("usage: apply_patch [patch-file] < unified diff or *** Begin Patch") }
fail("empty patch") unless defined $data && $data =~ /\S/;
if (index(substr($data,0,4096),'*** Begin Patch') >= 0 || $data =~ /^\s*\*\*\* Begin Patch/) { begin_patch($data); exit 0 }
my $strip = ($data =~ /^\s*--- a\//m && $data =~ /^\+\+\+ b\//m) ? 1 : 0;
require File::Temp;
my $dir=File::Temp::tempdir(CLEANUP=>1);
my $tmp="$dir/input";
open(my $h,'>:raw',$tmp) or fail("cannot write temporary patch");
print $h $data or fail("cannot write temporary patch");
close $h or fail("cannot close temporary patch");
# Let exec search PATH. On Linux 'command' is normally only a shell builtin.
# Never retry an attempted patch: rejected hunks can leave partial edits.
no warnings 'exec'; # Report launch failures only if the fallback also fails.
my $rc=system("patch","-p$strip","-N","-V","none","-r","$tmp.rej","-i",$tmp);
if ($rc == -1 && $!{ENOENT}) {
    $rc=system("git","apply","-p$strip","--whitespace=nowarn",$tmp);
}
fail("cannot launch patch or git: $!") if $rc == -1;
$rc==0 or fail("patch rejected (exit ".($rc>>8).")");
"##;

/// Install fixed helper executables into a private directory prepended to PATH.
/// Native toolchain binaries take precedence; these are the last-resort fallbacks.
pub(super) fn install(dir: &Path) -> io::Result<()> {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin)?;
    fs::create_dir(bin.join("fallback"))?;
    for (name, text) in [("fallback/rg", RG), ("apply_patch", APPLY_PATCH)] {
        let path = bin.join(name);
        fs::write(&path, text)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

// Regression tests for the security- and correctness-sensitive helper contracts.
#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Duration};

    fn command(
        dir: &Path,
        program: &str,
        args: &[&str],
        input: Option<&str>,
    ) -> std::process::Output {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(dir)
            .env(
                "PATH",
                format!(
                    "{}/bin:{}/bin/fallback:/usr/bin:/bin",
                    dir.display(),
                    dir.display()
                ),
            )
            .env("TMPDIR", dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(text) = input {
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let out = child.wait_with_output().unwrap();
                assert_eq!(out.status.code(), status.code());
                return out;
            }
            assert!(std::time::Instant::now() < deadline, "helper timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn helpers_preserve_patch_and_search_contracts() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        install(root)?;
        let file = root.join("sample");
        let original = "def a():\r\n    return 1\r\ndef b():\r\n    return 1";
        fs::write(&file, original)?;
        let patch = "*** Begin Patch\n*** Update File: sample\n@@\n-    return 1\n+    return 2\n*** End Patch\n";
        for anchor in ["@@", "@@ missing"] {
            let out = command(root, "apply_patch", &[], Some(&patch.replace("@@", anchor)));
            assert_eq!(out.status.code(), Some(2));
            if anchor == "@@" {
                assert!(String::from_utf8_lossy(&out.stderr).contains("lines 2, 4"));
            }
            assert_eq!(fs::read_to_string(&file)?, original);
        }
        let out = command(
            root,
            "apply_patch",
            &[],
            Some(&patch.replace("@@", "@@ def b():")),
        );
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            fs::read_to_string(&file)?,
            "def a():\r\n    return 1\r\ndef b():\r\n    return 2"
        );

        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/a.txt"), "alpha\nbeta\nGamma\n")?;
        fs::write(root.join("src/b.txt"), "nothing\n")?;
        let found = command(root, "rg", &["-ni", "gamma", "src"], None);
        assert_eq!(
            String::from_utf8_lossy(&found.stdout),
            "src/a.txt:3:Gamma\n"
        );
        assert_eq!(
            command(root, "rg", &["-n", "missing", "src"], None)
                .status
                .code(),
            Some(1)
        );
        let files = command(root, "rg", &["--files", "src"], None);
        assert_eq!(
            String::from_utf8_lossy(&files.stdout)
                .lines()
                .collect::<Vec<_>>(),
            ["src/a.txt", "src/b.txt"]
        );
        let glob = command(root, "rg", &["-n", "-g", "*.txt", "beta", "src"], None);
        assert!(String::from_utf8_lossy(&glob.stdout).contains("src/a.txt:2:beta"));
        // A standalone `command` binary exists on macOS but is absent on Linux.
        let lookup = root.join("bin/command");
        fs::write(&lookup, "#!/bin/sh\nexit 127\n")?;
        fs::set_permissions(lookup, fs::Permissions::from_mode(0o755))?;
        let diff =
            "--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n Gamma\n";
        let out = command(root, "apply_patch", &[], Some(diff));
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            fs::read_to_string(root.join("src/a.txt"))?,
            "alpha\nBETA\nGamma\n"
        );
        let begin = "*** Begin Patch\n*** Update File: src/a.txt\n@@\n alpha\n-BETA\n+gamma\n Gamma\n*** End Patch\n";
        assert_eq!(
            command(root, "apply_patch", &[], Some(begin)).status.code(),
            Some(0)
        );
        assert_eq!(
            fs::read_to_string(root.join("src/a.txt"))?,
            "alpha\ngamma\nGamma\n"
        );
        assert_eq!(
            command(root, "apply_patch", &[], Some("*** Begin Patch\n"))
                .status
                .code(),
            Some(2)
        );
        Ok(())
    }
}
