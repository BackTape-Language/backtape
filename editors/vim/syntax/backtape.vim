" Vim syntax file for BackTape (.bt)
if exists("b:current_syntax")
  finish
endif

" '!' ends the name of a function with effects: print!, read!
syn iskeyword @,48-57,_,192-255,!

syn match   btShebang   "\%^#!.*$"
syn match   btComment   "//.*$" contains=@Spell
syn region  btString    start=+"+ skip=+\\.+ end=+"+ oneline contains=btEscape,btInterp
syn match   btEscape    +\\[ntr0"\\{}]+ contained
syn region  btInterp    matchgroup=btDelimiter start="\\\@<!{" end="}" contained oneline contains=TOP,btBraces
syn region  btBraces    start="{" end="}" contained transparent oneline contains=TOP,btBraces

syn match   btNumber    "\<\%(0x[0-9a-fA-F_]\+\|0b[01_]\+\|\d[0-9_]*\%(\.\d[0-9_]*\)\=\%([eE][+-]\=\d\+\)\=\)\>"
syn match   btInline    "^\%(rust\|c\|cpp\)!\ze\s*{"
syn keyword btBoolean   true false none None stdin stdout stderr

syn keyword btDeclare   fn nextgroup=btDefined skipwhite
syn keyword btDeclare   type enum nextgroup=btDeclared skipwhite
syn match   btDefined   "\h\w*!\=" contained
syn match   btDeclared  "\h\w*" contained
syn keyword btModifier  export extern import os
syn keyword btStatement if else while for in break continue return match each gpu where with
syn keyword btWord      and or not
syn keyword btType      int float bool str
syn keyword btEffect    print! show! read! write! open! create! append! lines! chunks! input! exists! eof! args! exit! clock! sleep! random!
syn keyword btBuiltin   len push pop sum min max abs sqrt floor ceil round sin cos tan asin acos atan atan2 exp log log2 log10 pow wadd wsub wmul sort split lines words join trim upper lower reverse replace starts_with ends_with
syn keyword btBuiltin   find slice repeat chr ord range copy assert get remove keys values filter
" 'contains' is an argument of ':syn keyword', so it cannot be listed there.
syn match   btBuiltin   "\<contains\>"
syn match   btBuiltin   "\<\%(str\|int\|float\)\ze("
syn keyword btVariant   Some
syn match   btTypeName  "\<\u\w*\>"
syn match   btComptime  "\$"

hi def link btShebang   Comment
hi def link btInline    Statement
hi def link btComment   Comment
hi def link btString    String
hi def link btEscape    SpecialChar
hi def link btDelimiter Delimiter
hi def link btNumber    Number
hi def link btBoolean   Boolean
hi def link btDeclare   Keyword
hi def link btDefined   Function
hi def link btDeclared  Type
hi def link btModifier  Include
hi def link btStatement Statement
hi def link btWord      Operator
hi def link btType      Type
hi def link btEffect    Special
hi def link btBuiltin   Function
hi def link btVariant   Type
hi def link btTypeName  Type
hi def link btComptime  PreProc

let b:current_syntax = "backtape"
let b:comment_leader = "//"
setlocal commentstring=//\ %s
