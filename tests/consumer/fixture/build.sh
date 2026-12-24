# The fixture's build, as shell text for `bear parse sh -C /fixture`
# (regen.sh only; templates/entries hold the same compilations).
# The last line compiles through the symlinked directory `linked`.
/usr/bin/clang -c -Iinclude -o main.o main.c
/usr/bin/clang -c -Iinclude -DGREETING="\"hello world\"" -o greet.o greet.c
cd linked && /usr/bin/clang -c -I../include -o util.o util.c
