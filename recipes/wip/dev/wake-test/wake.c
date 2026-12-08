#include <stdio.h>
#include <unistd.h>
#include <pthread.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <fcntl.h>
#include <time.h>
static int wfd;
static double now(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec/1e9;}
static void *writer(void *a){sleep(2);write(wfd,"x",1);return 0;}
static void test(const char *name,int r,int w,int timeout){
  wfd=w; int ep=epoll_create1(EPOLL_CLOEXEC);
  struct epoll_event ev={.events=EPOLLIN,.data.u64=7}; epoll_ctl(ep,EPOLL_CTL_ADD,r,&ev);
  pthread_t t; pthread_create(&t,0,writer,0);
  double s=now(); struct epoll_event out[4]; int n=epoll_wait(ep,out,4,timeout);
  printf("%s: timeout=%d n=%d after %.2fs\n",name,timeout,n,now()-s); fflush(stdout);
  pthread_join(t,0); char b[8]; read(r,b,8); close(ep);
}
static pthread_mutex_t m=PTHREAD_MUTEX_INITIALIZER; static pthread_cond_t c=PTHREAD_COND_INITIALIZER;
static void *signaler(void *a){sleep(1);pthread_mutex_lock(&m);pthread_cond_signal(&c);pthread_mutex_unlock(&m);return 0;}
static void condtests(void){
  struct timespec ts; double s0;
  clock_gettime(CLOCK_REALTIME,&ts); ts.tv_sec+=2; s0=now();
  pthread_mutex_lock(&m); int r=pthread_cond_timedwait(&c,&m,&ts); pthread_mutex_unlock(&m);
  printf("cond_timedwait 2s (no signal): r=%d after %.2fs\n",r,now()-s0); fflush(stdout);
  pthread_t t; pthread_create(&t,0,signaler,0);
  clock_gettime(CLOCK_REALTIME,&ts); ts.tv_sec+=5; s0=now();
  pthread_mutex_lock(&m); r=pthread_cond_timedwait(&c,&m,&ts); pthread_mutex_unlock(&m);
  printf("cond_timedwait 5s (signal at 1s): r=%d after %.2fs\n",r,now()-s0); fflush(stdout);
  pthread_join(t,0);
  s0=now(); struct timespec d={1,500000000}; nanosleep(&d,0);
  printf("nanosleep 1.5s: after %.2fs\n",now()-s0); fflush(stdout);
}
int main(void){
  condtests();
  int p[2]; pipe2(p,O_CLOEXEC|O_NONBLOCK);
  test("pipe",p[0],p[1],-1);
  test("pipe",p[0],p[1],5000);
  int s[2]; socketpair(AF_UNIX,SOCK_STREAM|SOCK_NONBLOCK|SOCK_CLOEXEC,0,s);
  test("socketpair",s[0],s[1],-1);
  /* nested: outer epoll watches an inner epoll fd that watches a pipe */
  {
    int q[2]; pipe2(q,O_CLOEXEC|O_NONBLOCK);
    int inner=epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event iev={.events=EPOLLIN,.data.u64=1}; epoll_ctl(inner,EPOLL_CTL_ADD,q[0],&iev);
    int outer=epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event oev={.events=EPOLLIN,.data.u64=2}; epoll_ctl(outer,EPOLL_CTL_ADD,inner,&oev);
    wfd=q[1]; pthread_t t; pthread_create(&t,0,writer,0);
    double s0=now(); struct epoll_event out[4]; int n=epoll_wait(outer,out,4,6000);
    printf("nested epoll (6s timeout): n=%d after %.2fs\n",n,now()-s0); fflush(stdout);
    pthread_join(t,0);
    n=epoll_wait(inner,out,4,0); printf("inner ready after: n=%d\n",n);
    s0=now(); n=epoll_wait(outer,out,4,3000);
    printf("outer while inner already ready: n=%d after %.2fs\n",n,now()-s0); fflush(stdout);
  }
  int e=epoll_create1(0); struct epoll_event o[1]; double t0=now(); int n=epoll_wait(e,o,1,1500);
  printf("empty epoll 1500ms: n=%d after %.2fs\n",n,now()-t0);
  return 0;
}
