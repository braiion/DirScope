# Analyse de WinDirStat et choix de conception

Source étudiée : dépôt `windirstat/windirstat`, commit `e7ab3ba` du 27/12/2026, environ 50 000 lignes de C++23.

WinDirStat est aujourd'hui un bon logiciel : il lit la MFT, parcourt les dossiers à plusieurs threads et regroupe
ses mises à jour. Les gains possibles ne viennent pas du langage mais de l'organisation des données.

## Ce que fait WinDirStat, et ce que DirScope change

| Sujet | WinDirStat | DirScope |
|---|---|---|
| Lecture de la MFT | Parallèle **par fragment** (`FinderNtfs.cpp`, `for_each(par, runIndices)`). Une MFT d'un seul tenant est donc lue et décodée par un seul thread. | Blocs de 4 Mio répartis entre tous les cœurs, quelle que soit la fragmentation. |
| Liens parent → enfants | `unordered_map` de `vector`, puis création d'un objet par fichier. | Tri par dénombrement dans des tableaux plats. |
| Mémoire par fichier | Un objet `CItem` alloué séparément, nom en UTF-16, plus un pointeur chez le parent. | 48 octets dans un tableau unique, noms en WTF-8 dans une zone commune. |
| Totaux des dossiers | Regroupés par lots, puis remontés jusqu'à la racine par des compteurs atomiques. | Aucun compteur partagé : une passe linéaire à la fin. |
| Types de fichiers | Table indexée par chaîne dans chaque lot, puis table commune sous verrou. | Extension convertie en entier 16 bits, puis additions dans un tableau. |
| Tri des enfants | À la demande. | Une fois, en parallèle ; un dossier déplié s'affiche sans calcul. |
| Flux secondaires et index | Taille sur disque du flux principal. | Somme de tous les flux et des index : le journal USN, par exemple, est compté. |

## Repris de WinDirStat

* Repli sur le parcours des dossiers si la MFT est inaccessible.
* Une seule lecture à la fois sur les disques à plateaux.
* Fichiers en ligne (OneDrive…) jamais téléchargés par la recherche de doublons.
* Treemap à coussins de van Wijk, disposition « squarified ».

Le code de DirScope est une réécriture, mais il a été conçu après lecture des sources de WinDirStat (GPL v3 ou
ultérieure). Il est donc publié sous la même licence.

## Non repris

Récupération de fichiers effacés, stockage cloud (S3, Azure, WebDAV), appareils MTP, WSL, analyse des
permissions, sunburst et flame graph, compression NTFS, nettoyages personnalisés, traductions, rechargement
d'une analyse enregistrée, surveillance en direct. WinDirStat reste le bon choix pour ces usages.
