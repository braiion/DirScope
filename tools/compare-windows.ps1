# Compare les deux moteurs entre eux (-Part moteurs), ou DirScope et WinDirStat (-Part windirstat), sur C:.
# À lancer en administrateur.
param([ValidateSet('moteurs', 'windirstat')][string]$Part = 'moteurs')
$ErrorActionPreference = 'Stop'
$cli = Resolve-Path "$PSScriptRoot/../target/release/dirscope-cli.exe"
$tmp = Join-Path ([IO.Path]::GetTempPath()) 'dirscope-compare'
New-Item -ItemType Directory -Force $tmp | Out-Null

function Seconds([scriptblock]$b) { [math]::Round((Measure-Command $b).TotalSeconds, 2) }

if ($Part -eq 'moteurs') {
Write-Host "`n== Moteur MFT"
& $cli C:\ --engine mft --top 12 --types
if ($LASTEXITCODE -ne 0) { throw "MFT : code $LASTEXITCODE" }
Write-Host "`n== Fichiers de C:\Windows vus par chaque moteur"
& $cli C:\ --engine mft --top 0 --csv "$tmp/mft.csv" | Out-Null
& $cli C:\Windows --engine walk --top 0 --csv "$tmp/walk.csv"
$code = @'
import csv, sys
def load(p):
    with open(p, encoding='utf-8', errors='replace', newline='') as f:
        return {r['chemin']: r for r in csv.DictReader(f) if r['chemin'].startswith('C:\\Windows\\') and r['type'] == 'fichier'}
m, w = load(sys.argv[1]), load(sys.argv[2])
both = m.keys() & w.keys()
print('MFT', len(m), 'parcours', len(w), 'communs', len(both))
print('absents de la MFT', len(w.keys() - m.keys()), sorted(w.keys() - m.keys())[:5])
print('absents du parcours', len(m.keys() - w.keys()), sorted(m.keys() - w.keys())[:5])
diff = [k for k in both if m[k]['taille_logique'] != w[k]['taille_logique']]
print('tailles logiques différentes', len(diff), [(k, m[k]['taille_logique'], w[k]['taille_logique']) for k in diff[:5]])
# Les petits fichiers logés dans la MFT comptent 0 côté MFT et quelques octets côté parcours.
diff = [k for k in both if m[k]['lien_physique'] == w[k]['lien_physique'] == '0' and abs(int(m[k]['taille_disque']) - int(w[k]['taille_disque'])) >= 4096]
print('tailles disque différentes', len(diff))
for label, test in (('parcours = 0', lambda k: w[k]['taille_disque'] == '0'), ('parcours > MFT', lambda k: int(w[k]['taille_disque']) > int(m[k]['taille_disque'])), ('parcours < MFT', lambda k: 0 < int(w[k]['taille_disque']) < int(m[k]['taille_disque']))):
    s = sorted(k for k in diff if test(k))
    print(' ', label, len(s), [(k, m[k]['taille_disque'], w[k]['taille_disque'], m[k]['taille_logique']) for k in s[::max(1, len(s) // 3)][:3]])
print('total des fichiers communs, MFT', sum(int(m[k]['taille_disque']) for k in both), 'parcours', sum(int(w[k]['taille_disque']) for k in both))
if len(both) < 0.99 * len(w): sys.exit('la MFT manque des fichiers')
'@
Set-Content "$tmp/cmp.py" $code -Encoding utf8
python -X utf8 -I "$tmp/cmp.py" "$tmp/mft.csv" "$tmp/walk.csv"
if ($LASTEXITCODE -ne 0) { throw 'moteurs incohérents' }
exit 0
}

Write-Host "`n== WinDirStat (version publiée)"
Invoke-WebRequest https://github.com/windirstat/windirstat/releases/latest/download/WinDirStat.zip -OutFile "$tmp/wds.zip"
Expand-Archive -Force "$tmp/wds.zip" "$tmp/wds"
$wds = Get-ChildItem "$tmp/wds" -Recurse -Filter WinDirStat.exe | Where-Object FullName -match 'x64' | Select-Object -First 1
if (-not $wds) { throw 'exécutable WinDirStat x64 introuvable' }
Write-Host "$($wds.FullName) $($wds.VersionInfo.ProductVersion)"
# Même travail des deux côtés : analyser C: en lisant la MFT puis écrire un CSV complet. Passages alternés, cache chaud.
foreach ($i in 1..3) {
    $a = Seconds { & $cli C:\ --engine mft --top 0 --csv "$tmp/ds.csv" | Out-Null }
    $b = Seconds {
        $p = Start-Process $wds.FullName -ArgumentList '/SaveTo', "$tmp\wds.csv", 'C:\' -PassThru
        if (-not $p.WaitForExit(45000)) { Write-Host "délai dépassé, fenêtre : $($p.MainWindowTitle)"; $p.Kill() }
    }
    $rows = if (Test-Path "$tmp/wds.csv") { [Linq.Enumerable]::Count([IO.File]::ReadLines("$tmp/wds.csv")) } else { 0 }
    $mine = [Linq.Enumerable]::Count([IO.File]::ReadLines("$tmp/ds.csv"))
    Write-Host "passage $i : DirScope $a s ($mine lignes), WinDirStat $b s ($rows lignes)"
}

# Qui a raison sur la taille occupée ? L'espace utilisé annoncé par Windows sert d'arbitre.
$vol = Get-Volume C
Write-Host "Espace utilisé selon Windows : $($vol.Size - $vol.SizeRemaining)"
$code = @'
import csv, sys, collections
def load(p, name):
    with open(p, encoding='utf-8-sig', errors='replace', newline='') as f:
        return {r[name]: r for r in csv.DictReader(f)}
d, w = load(sys.argv[1], 'chemin'), load(sys.argv[2], 'Name')
print('total DirScope', d['C:\\']['taille_disque'], 'WinDirStat', w['C:\\']['Physical Size'])
files = [k for k in d.keys() & w.keys() if d[k]['type'] == 'fichier']
print('fichiers communs', len(files), 'DirScope seul', len(d.keys() - w.keys()), 'WinDirStat seul', len(w.keys() - d.keys()))
print('logiques différentes', sum(d[k]['taille_logique'] != w[k]['Logical Size'] for k in files))
c, n, ex = collections.Counter(), collections.Counter(), {}
for k in files:
    x = int(w[k]['Physical Size'] or 0) - int(d[k]['taille_disque'])
    t = 'lien physique' if d[k]['lien_physique'] == '1' else 'moins de 4 Kio' if abs(x) < 4096 else 'autre'
    if x: c[t] += x; n[t] += 1; ex.setdefault(t, []).append((abs(x), k, d[k]['taille_disque'], w[k]['Physical Size']))
for t in c: print('écart', t, n[t], 'fichiers', c[t], 'octets', sorted(ex[t], reverse=True)[:4])
print('dossiers et index DirScope', int(d['C:\\']['taille_disque']) - sum(int(r['taille_disque']) for r in d.values() if r['type'] == 'fichier'))
'@
Set-Content "$tmp/cmp2.py" $code -Encoding utf8
python -X utf8 -I "$tmp/cmp2.py" "$tmp/ds.csv" "$tmp/wds.csv"
exit 0
