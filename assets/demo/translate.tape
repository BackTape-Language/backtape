# Record from the repository root: cargo build --release --bins && vhs assets/demo/translate.tape
Output assets/demo/translate.gif

Set Shell bash
Set FontSize 18
Set Width 960
Set Height 820
Set Padding 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms

Hide
Type "export PATH=$PWD/target/release:$PATH BT_HOME=$(mktemp -d)"
Enter
Type "f=$BT_HOME/features/$(bt --version | cut -d' ' -f2)/cpp; mkdir -p $f; cp target/release/bt-feature-cpp $f"
Enter
Type "w=$(mktemp -d); cp assets/demo/fib.bt assets/demo/primes.c $w; cd $w; clear"
Enter
Sleep 1s
Show

Type "cat primes.c"
Sleep 300ms
Enter
Sleep 3s

Type "clear"
Sleep 300ms
Enter
Sleep 300ms

Type "bt translate primes.c"
Sleep 300ms
Enter
Sleep 2s

Type "cat primes.bt"
Sleep 300ms
Enter
Sleep 4s

Type "clear"
Sleep 300ms
Enter
Sleep 300ms

Type "bt run primes.bt"
Sleep 300ms
Enter
Sleep 4s
