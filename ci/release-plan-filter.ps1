<#
.SYNOPSIS
Called by common-ci's steps/release-plan.ps1 for each crate with changed
files. Returns the files whose change releases the crate.

.DESCRIPTION
A crate's Cargo.toml counts only when something other than the [package]
keys that describe the crate on crates.io changed, being its description,
the pages it points to (homepage, documentation, repository and readme), its
keywords, categories and authors. Those keys change no code a user builds,
so a change to them alone waits for the crate's next real release. Nor does
a change only to [dev-dependencies], [target.<target>.dev-dependencies] or a
table under either count, because Cargo builds those for the crate's tests,
examples and benchmarks, never for a crate that depends on it.

A Rust source file counts only when it differs once every item marked
exactly #[cfg(test)] is taken out of it, at the last tag and now, because
Cargo builds those items only for the crate's own tests. An item goes with
its attributes, any comments among them, and the whitespace before its first
attribute, back to the token or comment before that, so a test item added or
taken out whole changes nothing that counts. Everything else is compared as
written, comments and whitespace included.

The source is read as Rust tokens, so a brace, quote, '#' or '//' inside a
string, raw string, character or comment is part of it. An item is taken out
when its attributes include #[cfg(test)] and it sits where items do, being
the top of the file or the body of a module, an impl block, a trait or an
extern block, and it is a mod, fn, impl, trait, struct, enum, union, use,
const, static, type, extern crate or extern block, after any visibility and
qualifiers such as pub(crate), unsafe or async. It ends at its first ';', or
at the '}' closing its first '{', outside brackets, and an item ending in ';'
(use, const, static, type and extern crate) runs over any braces in its value.

The file counts, as a file that cannot be read reliably, when either side
cannot be read from git or is not valid UTF-8, a string, raw string,
character or comment is not closed, a bracket does not match, or a
#[cfg(test)] or #![cfg(test)] attribute is anywhere else: inside a function
body, a struct, an enum, a macro or a macro_rules body, on a statement, a
field or a variant, as an inner attribute, or on an item it does not name,
such as a macro call. The bodies of an enclosing module, impl block or trait
whose own attributes include one not listed in $KnownAttributes, or after an
inner attribute not listed there, are read as unknown too, because an
attribute macro may read the tests inside them. Only the exact attribute is
taken out, so #[cfg(any(test, unix))] and #[cfg_attr(test, ...)] are left in
and count. A test module in a file of its own, as #[cfg(test)] mod tests;
names, is a separate file and counts when it changes.

The workspace Cargo.toml, which ci/packages.json names in every crate's
ExtraPaths, counts only when [workspace.package] changed in a key other than
those, or [workspace.dependencies] changed, because those are what the
crates inherit. A change to its members, its profiles or anything else in it
changes nothing a published crate is built from, and nor does a comment.

Every other file counts.

Each manifest is read as TOML statements, so a value written over several
lines is one statement, and a bracket, quote or '#' inside a string is part
of the string. A dotted key belongs to the table it reaches, as in TOML, so
package.rust-version under [workspace] is a key of [workspace.package].
Statements are compared as written, case included, because Cargo reads keys
and values with case.

.PARAMETER RepoPath
The repository.

.PARAMETER Package
The crate's entry from ci/packages.json.

.PARAMETER From
The crate's last tag, which the files changed since.

.PARAMETER To
The commit the files changed up to. ci/tag-crate-releases.ps1 passes one
commit and its parent here, to leave out of the release notes a commit that
changed nothing that counts.

.PARAMETER Files
The changed files left after the plan's ignore lists, from the repository
root.
#>
param (
    [Parameter(Mandatory = $true)]
    [string]$RepoPath,
    [Parameter(Mandatory = $true)]
    $Package,
    [Parameter(Mandatory = $true)]
    [string]$From,
    [string]$To = 'HEAD',
    [string[]]$Files = @()
)
$ErrorActionPreference = "Stop"

# The keys of [package] or [workspace.package] that only describe a crate. A
# key may also be given as '<key>.workspace = true'.
$DescriptiveKeys = @(
    'authors', 'categories', 'description', 'documentation', 'homepage',
    'keywords', 'readme', 'repository'
)

$WorkspaceManifest = 'Cargo.toml'

# Moves the state of a TOML value across one line of it, being how deep it is
# in brackets and braces and which kind of string it is inside, if any. A '#'
# outside a string ends the line, as it starts a comment.
function Step-Value($State, [string]$Line) {
    $i = 0
    while ($i -lt $Line.Length) {
        $c = $Line[$i]
        $rest = $Line.Substring($i)
        if ($State.String -eq 'basic-multi') {
            if ($c -eq '\') {
                $i += 2
            } elseif ($rest.StartsWith('"""')) {
                $State.String = $null
                $i += 3
            } else {
                $i++
            }
        } elseif ($State.String -eq 'literal-multi') {
            if ($rest.StartsWith("'''")) {
                $State.String = $null
                $i += 3
            } else {
                $i++
            }
        } elseif ($State.String -eq 'basic') {
            if ($c -eq '\') {
                $i += 2
                continue
            }
            if ($c -eq '"') {
                $State.String = $null
            }
            $i++
        } elseif ($State.String -eq 'literal') {
            if ($c -eq "'") {
                $State.String = $null
            }
            $i++
        } elseif ($c -eq '#') {
            break
        } elseif ($rest.StartsWith('"""')) {
            $State.String = 'basic-multi'
            $i += 3
        } elseif ($rest.StartsWith("'''")) {
            $State.String = 'literal-multi'
            $i += 3
        } else {
            if ($c -eq '"') {
                $State.String = 'basic'
            } elseif ($c -eq "'") {
                $State.String = 'literal'
            } elseif ($c -eq '[' -or $c -eq '{') {
                $State.Depth++
            } elseif ($c -eq ']' -or $c -eq '}') {
                $State.Depth--
            }
            $i++
        }
    }
    # A string on one line cannot run past the end of it.
    if ($State.String -eq 'basic' -or $State.String -eq 'literal') {
        $State.String = $null
    }
}

function Test-ValueOpen($State) {
    return $State.Depth -gt 0 -or $null -ne $State.String
}

# The position of the first '=' outside a quoted key, or -1.
function Find-Equals([string]$Line) {
    $quote = $null
    for ($i = 0; $i -lt $Line.Length; $i++) {
        $c = $Line[$i]
        if ($null -ne $quote) {
            if ($c -eq $quote) {
                $quote = $null
            }
        } elseif ($c -eq '"' -or $c -eq "'") {
            $quote = $c
        } elseif ($c -eq '=') {
            return $i
        }
    }
    return -1
}

# The table a header names, with the spaces TOML allows around its dots taken
# out, so [ package ] is package.
function Get-TableName([string]$Header) {
    $inner = [regex]::Match($Header, '^\[\[?(.*?)\]\]?\s*(#.*)?$').Groups[1].Value
    return ($inner.Trim() -replace '\s*\.\s*', '.')
}

# The statements of a manifest, each with the table it sits in, its first key
# for a key and value, and its text, being its lines trimmed and joined. A
# value written over several lines is one statement.
function Get-Statements([string[]]$Lines) {
    $table = ''
    $statement = $null
    $state = $null
    foreach ($line in $Lines) {
        $text = $line.Trim()
        if ($null -ne $statement) {
            $statement.Text += "`n$text"
            Step-Value $state $line
            if ((Test-ValueOpen $state) -eq $false) {
                $statement
                $statement = $null
            }
            continue
        }
        if ($text -eq '') {
            continue
        }
        if ($text.StartsWith('#')) {
            [pscustomobject]@{ Kind = 'comment'; Table = $table; Key = $null; Text = $text }
            continue
        }
        if ($text.StartsWith('[')) {
            $table = Get-TableName $text
            [pscustomobject]@{ Kind = 'header'; Table = $table; Key = $null; Text = $text }
            continue
        }
        $equals = Find-Equals $text
        $parts = @()
        $key = $null
        if ($equals -gt 0) {
            $parts = @($text.Substring(0, $equals) -split '\.' |
                ForEach-Object { $_.Trim().Trim('"', "'") })
            $key = $parts[0]
        }
        $current = [pscustomobject]@{
            Kind = 'value'; Table = $table; Key = $key; KeyParts = $parts
            Text = $text
        }
        $state = [pscustomobject]@{ Depth = 0; String = $null }
        if ($equals -ge 0) {
            Step-Value $state $text.Substring($equals + 1)
        }
        if (Test-ValueOpen $state) {
            $statement = $current
        } else {
            $current
        }
    }
    if ($null -ne $statement) {
        $statement
    }
}

function Test-Descriptive($Statement) {
    return $Statement.Kind -ceq 'value' -and $DescriptiveKeys -ccontains $Statement.Key
}

# True for a statement in [dev-dependencies] or
# [target.<target>.dev-dependencies], or in a table under either, by its
# header or by the dotted key it is written with. A target written in a way
# the pattern does not take, such as a quoted name holding a dot, counts.
function Test-DevDependency($Statement) {
    $path = $Statement.Table
    if ($Statement.Kind -ceq 'value' -and @($Statement.KeyParts).Count -gt 0) {
        $path = (@($Statement.Table | Where-Object { $_ }) +
            @($Statement.KeyParts)) -join '.'
    }
    return $path -cmatch
        '^(target\.(''[^''.]*''|"[^".]*"|[^.''"]+)\.)?dev-dependencies(\.|$)'
}

# The text of a crate's manifest that counts, being every statement apart
# from the descriptive keys of [package] and the dev-dependencies, each after
# the table it sits in.
function Get-CrateText([string[]]$Lines) {
    $counted = foreach ($statement in (Get-Statements $Lines)) {
        if ($statement.Table -ceq 'package' -and (Test-Descriptive $statement)) {
            continue
        }
        if (Test-DevDependency $statement) {
            continue
        }
        "[$($statement.Table)] $($statement.Text)"
    }
    return $counted -join "`n"
}

# The text of the workspace manifest that counts, being the keys of
# [workspace.package] that do not only describe a crate, any table under it,
# and every key of [workspace.dependencies] and its sub-tables, each after its
# table. A key's table is the header it sits under joined with every part of
# its dotted key but the last, and an inline table holding [workspace.package]
# or [workspace] whole counts whole.
function Get-WorkspaceText([string[]]$Lines) {
    $counted = foreach ($statement in (Get-Statements $Lines)) {
        if ($statement.Kind -cne 'value') {
            continue
        }
        $header = @($statement.Table | Where-Object { $_ })
        $parts = @($statement.KeyParts)
        if ($parts.Count -eq 0) {
            $table = $statement.Table
            $full = $table
            $leaf = $null
        } else {
            $table = (@($header) + @($parts | Select-Object -SkipLast 1)) -join '.'
            $full = (@($header) + $parts) -join '.'
            $leaf = $parts[-1]
        }
        $packageKey = ($table -ceq 'workspace.package' -and
            $DescriptiveKeys -cnotcontains $leaf) -or
            $table.StartsWith('workspace.package.', [StringComparison]::Ordinal)
        $dependency = $full -ceq 'workspace.dependencies' -or
            $full.StartsWith('workspace.dependencies.', [StringComparison]::Ordinal)
        $whole = $full -ceq 'workspace' -or $full -ceq 'workspace.package'
        if ($packageKey -or $dependency -or $whole) {
            "[$table] $($statement.Text)"
        }
    }
    return $counted -join "`n"
}

# One Rust token at the position the match starts from. Whitespace and
# comments, nested block comments included, are matched to be stepped over.
# 'bad' is a string, raw string, character or block comment that is not
# closed, or a quote that starts none of them, which makes the file count.
$RustToken = [regex]::new('\G(?:' + (@(
        '(?<space>\s+)'
        '(?<comment>//[^\n]*)'
        '(?<comment>/\*(?>(?:(?!/\*|\*/)[\s\S])+|/\*(?<depth>)|\*/(?<-depth>))*(?(depth)(?!))\*/)'
        '(?<bad>/\*)'
        '(?:br|cr|r)(?<hashes>#*)"[\s\S]*?"\k<hashes>'
        '(?<bad>(?:br|cr|r)#*")'
        '[bc]?"(?:[^"\\]|\\[\s\S])*"'
        '(?<bad>[bc]?")'
        'b?''(?:[\uD800-\uDBFF][\uDC00-\uDFFF]|[^''\\\r\n]|\\(?:u\{[0-9A-Fa-f_]{1,8}\}|x[0-9A-Fa-f]{2}|[nrt\\0''"]))'''
        '''(?:r#)?[\p{L}\p{Nl}_][\p{L}\p{Nl}\p{Nd}\p{Mn}\p{Mc}\p{Pc}]*'
        '(?<bad>b?'')'
        '(?:r#)?[\p{L}\p{Nl}_][\p{L}\p{Nl}\p{Nd}\p{Mn}\p{Mc}\p{Pc}]*'
        '\d\w*'
        '[\s\S]'
    ) -join '|') + ')')

# The attributes that are read as they are written, on a module, impl block
# or trait around a test item, or as an inner attribute before it. Any other
# attribute may be a macro that reads the items inside, tests included. An
# attribute is named by its path, and a path starting with one of
# $KnownAttributeTools is known too. #[cfg_attr] is known when each attribute
# it adds is.
$KnownAttributes = @(
    'allow', 'automatically_derived', 'cfg', 'cold', 'deny', 'deprecated',
    'doc', 'expect', 'forbid', 'ignore', 'inline', 'macro_use',
    'must_use', 'no_implicit_prelude', 'no_std', 'non_exhaustive', 'path',
    'recursion_limit', 'should_panic', 'test', 'track_caller', 'warn'
)
$KnownAttributeTools = @('clippy', 'rustdoc', 'rustfmt')

class RustToken {
    [string]$Text
    [int]$Start
    [int]$End
    # Where the whitespace before the token starts, being the end of the
    # token or comment before it.
    [int]$Gap
}

# The tokens of Rust source, comments and whitespace left out, or $null when
# the source does not read as Rust tokens.
function Get-RustTokens([string]$Text) {
    $tokens = [Collections.Generic.List[RustToken]]::new()
    $space = $RustToken.GroupNumberFromName('space')
    $comment = $RustToken.GroupNumberFromName('comment')
    $bad = $RustToken.GroupNumberFromName('bad')
    $position = 0
    $gap = 0
    while ($position -lt $Text.Length) {
        $match = $RustToken.Match($Text, $position)
        if (-not $match.Success -or $match.Groups[$bad].Success) {
            return $null
        }
        $end = $position + $match.Length
        if ($match.Groups[$comment].Success) {
            $gap = $end
        } elseif (-not $match.Groups[$space].Success) {
            $tokens.Add([RustToken]@{
                Text = $match.Value; Start = $position; End = $end; Gap = $gap })
            $gap = $end
        }
        $position = $end
    }
    return , $tokens
}

# The index of the bracket that closes the one at $Open, or -1 when the
# brackets between do not match.
function Find-Close([string[]]$Words, [int]$Open) {
    $closers = [Collections.Generic.Stack[string]]::new()
    for ($k = $Open; $k -lt $Words.Count; $k++) {
        $word = $Words[$k]
        if ($word -ceq '(') {
            $closers.Push(')')
        } elseif ($word -ceq '[') {
            $closers.Push(']')
        } elseif ($word -ceq '{') {
            $closers.Push('}')
        } elseif ($word -ceq ')' -or $word -ceq ']' -or $word -ceq '}') {
            if ($closers.Count -eq 0 -or $closers.Pop() -cne $word) {
                return -1
            }
            if ($closers.Count -eq 0) {
                return $k
            }
        }
    }
    return -1
}

# True when the attribute whose '[' is at $Open is exactly #[cfg(test)].
function Test-CfgTest([string[]]$Words, [int]$Open) {
    return $Words[$Open] -ceq '[' -and $Words[$Open + 1] -ceq 'cfg' -and
        $Words[$Open + 2] -ceq '(' -and $Words[$Open + 3] -ceq 'test' -and
        $Words[$Open + 4] -ceq ')' -and $Words[$Open + 5] -ceq ']'
}

# True when the attribute from the token after its '[' at $First up to its
# ']' at $Close is one of $KnownAttributes, or a #[cfg_attr] adding only
# those.
function Test-KnownAttribute([string[]]$Words, [int]$First, [int]$Close) {
    $name = $Words[$First]
    if ($Words[$First + 1] -ceq ':' -and $Words[$First + 2] -ceq ':' -and
        $KnownAttributeTools -ccontains $name) {
        return $true
    }
    if ($name -ceq 'cfg_attr' -and $Words[$First + 1] -ceq '(') {
        $end = Find-Close $Words ($First + 1)
        if ($end -lt 0 -or $end -ge $Close) {
            return $false
        }
        # The attributes it adds follow the condition, after commas outside
        # brackets.
        $starts = @()
        $k = $First + 2
        while ($k -lt $end) {
            $word = $Words[$k]
            if ($word -ceq '(' -or $word -ceq '[' -or $word -ceq '{') {
                $k = Find-Close $Words $k
                if ($k -lt 0) {
                    return $false
                }
            } elseif ($word -ceq ',' -and $k + 1 -lt $end) {
                $starts += $k + 1
            }
            $k++
        }
        foreach ($start in $starts) {
            if (-not (Test-KnownAttribute $Words $start $end)) {
                return $false
            }
        }
        return $true
    }
    $next = $Words[$First + 1]
    return $KnownAttributes -ccontains $name -and
        ($next -ceq '(' -or $next -ceq '=' -or $next -ceq ']' -or $next -ceq ',' -or
            $First + 1 -eq $Close)
}

# What the item from $Start is, after its visibility and qualifiers, as the
# keyword that names it, 'extern-block' for an extern block, 'extern-crate'
# for extern crate, or $null for anything else.
function Get-ItemKind([string[]]$Words, [int]$Start) {
    $k = $Start
    while ($k -lt $Words.Count) {
        $word = $Words[$k]
        $next = $Words[$k + 1]
        if ($word -ceq 'pub') {
            $k++
            if ($Words[$k] -ceq '(') {
                $k = Find-Close $Words $k
                if ($k -lt 0) {
                    return $null
                }
                $k++
            }
        } elseif ($word -cin 'unsafe', 'async', 'safe', 'default', 'auto') {
            $k++
        } elseif ($word -ceq 'const' -and $next -cin 'fn', 'unsafe', 'async', 'extern') {
            $k++
        } elseif ($word -ceq 'extern') {
            if ($next -ceq 'crate') {
                return 'extern-crate'
            }
            if ($null -ne $next -and $next.StartsWith('"')) {
                $k++
                $next = $Words[$k + 1]
            }
            if ($next -ceq '{') {
                return 'extern-block'
            }
            $k++
        } elseif ($word -cin 'mod', 'fn', 'impl', 'trait', 'struct', 'enum',
            'union', 'use', 'const', 'static', 'type') {
            return $word
        } else {
            return $null
        }
    }
    return $null
}

# The index of the last token of the item from $Start, of the kind
# Get-ItemKind gives, or -1. It ends at its first ';', or at the '}' closing
# its first '{', outside brackets. An item that ends in ';' runs over braces.
function Find-ItemEnd([string[]]$Words, [int]$Start, [string]$Kind) {
    $braces = $Kind -cin 'mod', 'fn', 'impl', 'trait', 'struct', 'enum',
        'union', 'extern-block'
    for ($k = $Start; $k -lt $Words.Count; $k++) {
        $word = $Words[$k]
        if ($word -ceq '(' -or $word -ceq '[' -or $word -ceq '{') {
            $close = Find-Close $Words $k
            if ($close -lt 0) {
                return -1
            }
            if ($braces -and $word -ceq '{') {
                return $close
            }
            $k = $close
        } elseif ($word -ceq ')' -or $word -ceq ']' -or $word -ceq '}') {
            return -1
        } elseif ($word -ceq ';') {
            return $k
        }
    }
    return -1
}

# Rust source with every item marked exactly #[cfg(test)] taken out, as the
# description says, or $null when the source cannot be read reliably. The
# reason it cannot is left in $script:RustUnread.
function Get-RustCode([string]$Text) {
    $tokens = Get-RustTokens $Text
    if ($null -eq $tokens) {
        $script:RustUnread = 'a string, character or comment is not closed'
        return $null
    }
    [string[]]$words = foreach ($token in $tokens) { $token.Text }
    # One frame for the file and one for each bracket open around the token.
    # Items is true where items sit, Expect where the next item starts, and
    # Kind and Unknown describe the item in hand, Unknown being true when its
    # attributes hold one not known.
    $frames = [Collections.Generic.Stack[object]]::new()
    $frames.Push([pscustomobject]@{
        Close = $null; Items = $true; Expect = $true; Kind = $null; Unknown = $false })
    $cuts = [Collections.Generic.List[int[]]]::new()
    $i = 0
    while ($i -lt $words.Count) {
        $word = $words[$i]
        $frame = $frames.Peek()
        if ($word -ceq '#') {
            $inner = $words[$i + 1] -ceq '!'
            $open = if ($inner) { $i + 2 } else { $i + 1 }
            if ($words[$open] -ceq '[') {
                $test = Test-CfgTest $words $open
                $atItem = $frame.Items -and $frame.Expect
                if ($test -and ($inner -or -not $atItem)) {
                    $where = if ($inner) { 'an inner #![cfg(test)]' } else { '#[cfg(test)] where no item starts' }
                    $script:RustUnread = "$where, at offset $($tokens[$i].Start)"
                    return $null
                }
                if ($atItem -and $inner) {
                    $close = Find-Close $words $open
                    if ($close -lt 0) {
                        $script:RustUnread = 'a bracket does not match'
                        return $null
                    }
                    if (-not (Test-KnownAttribute $words ($open + 1) $close)) {
                        $frame.Items = $false
                    }
                    $i = $close + 1
                    continue
                }
                if ($atItem) {
                    $j = $i
                    $hasTest = $false
                    $unknown = $false
                    while ($words[$j] -ceq '#' -and $words[$j + 1] -ceq '[') {
                        $close = Find-Close $words ($j + 1)
                        if ($close -lt 0) {
                            $script:RustUnread = 'a bracket does not match'
                            return $null
                        }
                        if (Test-CfgTest $words ($j + 1)) {
                            $hasTest = $true
                        } elseif (-not (Test-KnownAttribute $words ($j + 2) $close)) {
                            $unknown = $true
                        }
                        $j = $close + 1
                    }
                    if (-not $hasTest) {
                        $frame.Unknown = $unknown
                        $i = $j
                        continue
                    }
                    $kind = Get-ItemKind $words $j
                    if ($null -eq $kind) {
                        $script:RustUnread = "#[cfg(test)] on an item not read, at offset $($tokens[$i].Start)"
                        return $null
                    }
                    $end = Find-ItemEnd $words $j $kind
                    if ($end -lt 0) {
                        $script:RustUnread = "the end of a #[cfg(test)] item not found, at offset $($tokens[$i].Start)"
                        return $null
                    }
                    $cuts.Add(@($tokens[$i].Gap, $tokens[$end].End))
                    $i = $end + 1
                    continue
                }
            }
        }
        if ($frame.Items -and $frame.Expect -and $word -cne ';' -and $word -cne '}') {
            $frame.Kind = Get-ItemKind $words $i
            $frame.Expect = $false
        }
        if ($word -ceq '(' -or $word -ceq '[' -or $word -ceq '{') {
            $items = $word -ceq '{' -and $frame.Items -and -not $frame.Unknown -and
                $frame.Kind -cin 'mod', 'impl', 'trait', 'extern-block'
            $close = switch ($word) { '(' { ')' } '[' { ']' } '{' { '}' } }
            $frames.Push([pscustomobject]@{
                Close = $close; Items = $items; Expect = $items; Kind = $null; Unknown = $false })
        } elseif ($word -ceq ')' -or $word -ceq ']' -or $word -ceq '}') {
            if ($frames.Count -le 1 -or $frame.Close -cne $word) {
                $script:RustUnread = 'a bracket does not match'
                return $null
            }
            $null = $frames.Pop()
            $frame = $frames.Peek()
            if ($word -ceq '}' -and $frame.Items) {
                $frame.Expect = $true
                $frame.Kind = $null
                $frame.Unknown = $false
            }
        } elseif ($word -ceq ';' -and $frame.Items) {
            $frame.Expect = $true
            $frame.Kind = $null
            $frame.Unknown = $false
        }
        $i++
    }
    if ($frames.Count -ne 1) {
        $script:RustUnread = 'a bracket is not closed'
        return $null
    }
    $code = [Text.StringBuilder]::new()
    $from = 0
    foreach ($cut in $cuts) {
        $null = $code.Append($Text, $from, $cut[0] - $from)
        $from = $cut[1]
    }
    $null = $code.Append($Text, $from, $Text.Length - $from)
    return $code.ToString()
}

# A file at a commit as text, or $null when git does not have it there or it
# is not valid UTF-8. The bytes are read as they are, so line endings and a
# byte order mark are kept.
function Get-SourceText([string]$Ref, [string]$Path) {
    $start = [Diagnostics.ProcessStartInfo]::new('git')
    foreach ($argument in @('-C', $RepoPath, 'show', "${Ref}:$Path")) {
        $start.ArgumentList.Add($argument)
    }
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.UseShellExecute = $false
    $process = [Diagnostics.Process]::Start($start)
    $errors = $process.StandardError.ReadToEndAsync()
    $bytes = [IO.MemoryStream]::new()
    $process.StandardOutput.BaseStream.CopyTo($bytes)
    $process.WaitForExit()
    $null = $errors.Result
    if ($process.ExitCode -ne 0) {
        return $null
    }
    try {
        return [Text.UTF8Encoding]::new($false, $true).GetString($bytes.ToArray())
    } catch [ArgumentException] {
        return $null
    }
}

# True when the Rust source file changed in what counts, or is missing or
# cannot be read on one side.
function Test-RustChanged([string]$Path) {
    $script:RustUnread = $null
    $before = Get-SourceText $From $Path
    $after = Get-SourceText $To $Path
    if ($null -eq $before -or $null -eq $after) {
        return $true
    }
    $before = Get-RustCode $before
    $after = Get-RustCode $after
    if ($null -eq $before -or $null -eq $after) {
        Write-Verbose "$Path counts, as it cannot be read reliably: $script:RustUnread"
        return $true
    }
    return $before -cne $after
}

function Get-ManifestLines([string]$Ref, [string]$Path) {
    $PSNativeCommandUseErrorActionPreference = $false
    $lines = @(git -C $RepoPath show "${Ref}:$Path" 2>$null)
    $found = $LASTEXITCODE -eq 0
    $global:LASTEXITCODE = 0
    if (-not $found) {
        return $null
    }
    return $lines
}

# True when the manifest changed in what counts, or is missing on one side.
function Test-ManifestChanged([string]$Path, [scriptblock]$Read) {
    $before = Get-ManifestLines $From $Path
    $after = Get-ManifestLines $To $Path
    if ($null -eq $before -or $null -eq $after) {
        return $true
    }
    return (& $Read $before) -cne (& $Read $after)
}

$manifest = "$($Package.Path)/Cargo.toml"
foreach ($file in $Files) {
    if ($file -ceq $manifest) {
        if (Test-ManifestChanged $file ${function:Get-CrateText}) {
            $file
        }
    } elseif ($file -ceq $WorkspaceManifest) {
        if (Test-ManifestChanged $file ${function:Get-WorkspaceText}) {
            $file
        }
    } elseif ($file.EndsWith('.rs', [StringComparison]::Ordinal)) {
        if (Test-RustChanged $file) {
            $file
        }
    } else {
        $file
    }
}
