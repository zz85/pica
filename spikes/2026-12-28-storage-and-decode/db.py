import sqlite3, duckdb, numpy as np, time, os, random
N=1_000_000
for f in ('s.db','s.db-wal','s.db-shm','d.duckdb','d.duckdb.wal','p.parquet'):
    if os.path.exists(f): os.remove(f)
def med(fn,n=5):
    ts=[]
    for _ in range(n):
        t=time.perf_counter(); r=fn(); ts.append((time.perf_counter()-t)*1e3)
    return sorted(ts)[n//2], r
d=duckdb.connect('d.duckdb')
d.execute(f"""create table photos as select range::bigint id, '/Volumes/Photos/'||(2005+hash(range)%20)||'/Event '||(hash(range*7)%4000)||'/IMG_'||lpad((range%10000)::varchar,4,'0')||'.HEIC' path,
 (hash(range*7)%4000)::int folder_id, (1104537600+hash(range*3)%662688000)::bigint taken_at, 4032 w, 3024 h, (hash(range*5)%6000000)::int size,
 (case when hash(range*11)%10<7 then 0 else hash(range*13)%6 end)::int rating, 0 flag, (hash(range*17)%25)::int camera_id, (100*(1+hash(range*19)%64))::int iso,
 (hash(range*23)%180)::double-90 lat, (hash(range*29)%360)::double-180 lon from range({N})""")
d.execute("create unique index pk on photos(id)"); d.execute("checkpoint")
d.execute("copy photos to 'p.parquet' (format parquet, compression zstd)")
rows=d.execute("select * from photos").fetchall()
s=sqlite3.connect('s.db',isolation_level=None)
s.execute("pragma journal_mode=wal"); s.execute("pragma synchronous=normal"); s.execute("pragma mmap_size=2000000000"); s.execute("pragma cache_size=-65536")
s.execute("create table photos(id integer primary key,path text,folder_id int,taken_at int,w int,h int,size int,rating int,flag int,camera_id int,iso int,lat real,lon real)")
t=time.perf_counter(); s.execute("begin"); s.executemany("insert into photos values(?,?,?,?,?,?,?,?,?,?,?,?,?)",rows); s.execute("commit"); print(f"sqlite bulk insert {N/(time.perf_counter()-t):,.0f} rows/s")
s.execute("create index grid on photos(taken_at desc,id,w,h,rating,flag,folder_id,camera_id)")
t=time.perf_counter(); s.execute("create virtual table fts using fts5(path,content='photos',content_rowid='id',tokenize='trigram',detail=none)"); s.execute("insert into fts(fts) values('rebuild')"); print(f"fts trigram build {time.perf_counter()-t:.1f}s")
s.execute("pragma wal_checkpoint(truncate)")
print("MB: sqlite(with fts+index) %.0f  duckdb %.0f  parquet %.0f"%tuple(os.path.getsize(f)/1e6 for f in('s.db','d.duckdb','p.parquet')))
g="select id,taken_at,w,h,rating,flag,folder_id,camera_id from photos order by taken_at desc"
print("grid index load  sqlite %.0f ms | duckdb %.0f ms | parquet %.0f ms"%(med(lambda:sum(1 for _ in s.execute(g)),3)[0],med(lambda:d.execute(g).fetchnumpy(),3)[0],med(lambda:duckdb.sql(g.replace('photos',"'p.parquet'")).fetchnumpy(),3)[0]))
f="select id from photos where camera_id=3 and rating>=4 and taken_at between 1400000000 and 1600000000 order by taken_at desc"
a,ra=med(lambda:s.execute(f).fetchall()); b,rb=med(lambda:d.execute(f).fetchnumpy()); 
c=d.execute(g).fetchnumpy(); cam,rat,ta,ids=(np.asarray(c[k]) for k in('camera_id','rating','taken_at','id'))
m,rm=med(lambda:ids[(cam==3)&(rat>=4)&(ta>=1400000000)&(ta<=1600000000)],20)
print(f"filter 3 cols    sqlite {a:.1f} ms | duckdb {b:.1f} ms | in-memory columns {m:.2f} ms   ({len(ra)},{len(rb['id'])},{len(rm)} hits)")
h=lambda x:f"select {x} m,count(*) from photos group by 1 order by 1"
print("by-month counts  sqlite %.0f ms | duckdb %.1f ms"%(med(lambda:s.execute(h("strftime('%Y-%m',taken_at,'unixepoch')")).fetchall(),3)[0],med(lambda:d.execute(h("date_trunc('month',to_timestamp(taken_at))")).fetchall())[0]))
ks=[random.randrange(N) for _ in range(1000)]
def pt(c): 
    for k in ks: c.execute("select * from photos where id=?",(k,)).fetchone()
print("point lookup     sqlite %.1f us | duckdb %.0f us"%(med(lambda:pt(s),3)[0],med(lambda:pt(d),3)[0]))
def up(c):
    for k in ks[:200]: c.execute("begin"); c.execute("update photos set rating=5 where id=?",(k,)); c.execute("commit")
print("rate one photo   sqlite %.3f ms | duckdb %.2f ms (committed)"%(med(lambda:up(s),3)[0]/200,med(lambda:up(d),3)[0]/200))
for q in('event 1234','img_0042','2019/event 77'):
    x,r=med(lambda:s.execute("select rowid from fts where path like ? limit 500",(f'%{q}%',)).fetchall()); print(f"substring search '{q}' sqlite trigram {x:.1f} ms ({len(r)} hits)")
print('memory of hot columns: %.0f MB per 1M photos'%(sum(np.asarray(v).nbytes for v in c.values())/1e6), '| duckdb',duckdb.__version__,'sqlite',sqlite3.sqlite_version)
