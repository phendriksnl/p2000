import re
def lijst(src,naam):
    if naam not in src: return []
    i=src.index("const "+naam); blok=src[i:src.index("];",i)]
    return [(m.group(1),re.findall(r'"((?:[^"\\]|\\.)*)"',m.group(2))) for m in re.finditer(r'\(\s*"([a-z_]+)",\s*"[^"]*",\s*&\[(.*?)\]\s*,?\s*\)',blok,re.S)]
def laad(pad):
    src=open(pad).read(); so=lijst(src,"SOORTEN"); vn=lijst(src,"VANGNET"); posten=" posten " in src; rit='"ambulancerit"' in src
    def soort(t):
        l=" "+t.lower()+" "
        for c,ws in so:
            if any(w in l for w in ws): return c
        e=(t.split() or [""])[0]
        if e in("B","B1","B2"): return "besteld"
        if " vws " in l or (posten and " posten " in l): return "vws"
        for c,ws in vn:
            if any(w in l for w in ws): return c
        if rit and e in("A0","A1","A2"): return "ambulancerit"
    return soort
def is_test(t, nieuw=True):
    l=t.strip().lower()
    if not nieuw: return l.startswith(("testoproep","test ","test,")) or l=="test" or "proefalarm" in l
    return l.startswith(("testoproep","testmelding","test ","test,","test!","test:","test.")) or l=="test" or any(x in l for x in("proefalarm","oefalarm","systeemtest","oproep mob"))
