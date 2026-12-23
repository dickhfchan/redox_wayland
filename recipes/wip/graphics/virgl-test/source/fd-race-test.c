// fd-race-test SECONDS: threads that open and close files, and threads that dup2 and close,
// must not lock each other out (relibc took the two locks of its file table in both orders)
#include <pthread.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdatomic.h>
static atomic_long n[4]; static atomic_int stop;
static void *t(void *a){ long i=(long)a; int b=open("/etc/passwd",O_RDONLY);
  while(!stop){ int f=(i&1)?dup2(b,40+i):open("/etc/passwd",O_RDONLY|O_CLOEXEC); if(f>=0) close(f); n[i]++; } return 0; }
int main(int c,char**v){ int s=c>1?atoi(v[1]):10; pthread_t p[4]; for(long i=0;i<4;i++) pthread_create(&p[i],0,t,(void*)i);
  long last=-1; for(int k=0;k<s;k++){ sleep(1); long sum=n[0]+n[1]+n[2]+n[3]; if(sum==last){ static const char m[]="fd-race: STUCK\n"; write(1,m,sizeof m-1); printf("after %ld operations\n",sum); fflush(stdout); _exit(1);} last=sum; }
  stop=1; for(int i=0;i<4;i++) pthread_join(p[i],0); printf("fd-race: OK, open %ld dup %ld in %d s\n",n[0]+n[2],n[1]+n[3],s); return 0; }
