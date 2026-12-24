#include <stdio.h>

#include "greet.h"

#ifndef GREETING
#error "GREETING is not defined: the -D flag was lost"
#endif

void greet(void)
{
    puts(GREETING);
}
