# DirScope

Analyseur d'espace disque en Rust, inspiré de WinDirStat : arborescence triée, treemap, types de fichiers,
plus gros fichiers, éléments inutilisés, doublons, recherche, corbeille et suppression définitive.

[English version](README.md) · [Télécharger](https://github.com/braiion/DirScope/releases) · [Sécurité](SECURITY.md)

Gratuit, sans installation, sans compte, sans accès réseau. Créé par [braiion](https://github.com/braiion) avec
[Claude](https://claude.com/claude-code), l'assistant IA d'Anthropic, qui a écrit le code sous sa direction. Sans lien
officiel avec Anthropic ni avec l'équipe WinDirStat.

## Utilisation

* `dirscope.exe` : interface graphique. `dirscope.exe C:\ D:\` lance directement une analyse.
* `dirscope-cli.exe C:\ --types --files --dupes --csv rapport.csv` : ligne de commande (`--help` pour tout voir).

Téléchargement : `dirscope-windows-x64.zip` dans les [versions publiées](https://github.com/braiion/DirScope/releases),
fabriqué par GitHub à partir du code public.

Interface en français ou en anglais (boutons FR et EN). La carte se masque avec le bouton « Carte » ou `Ctrl+M`.

Raccourcis : `Ctrl+F` rechercher, `F5` actualiser, `Suppr` corbeille, `Maj+Suppr` suppression définitive, `Retour arrière` remonter dans la carte,
`Échap` désélectionner, flèches pour naviguer. Un dossier peut être glissé dans la fenêtre.

La lecture directe de la MFT sert pour un **disque NTFS entier**, en **administrateur**. Sinon, DirScope parcourt les
dossiers.

## Plusieurs disques

Les disques cochés sont analysés en même temps puis réunis : arborescence, plus gros fichiers, inutilisés, doublons et
recherche portent sur l'ensemble. Un disque illisible n'empêche pas les autres d'aboutir. Les partitions d'un même disque
à plateaux passent l'une après l'autre, car les lire ensemble serait plus lent.

Le pourcentage est exact en lecture NTFS directe. En parcours de dossiers il est estimé (`≈`) d'après l'espace occupé, et
peut sauter à la fin si des dossiers sont illisibles. Le total pondère chaque disque par son espace occupé.

## Demander conseil à une IA

Après une analyse, le bouton « IA » permet de la partager avec Claude ou un autre assistant compatible MCP, puis de lui
demander : « Qu'est-ce qui prend de la place pour rien ? ». Connexion à faire une seule fois : double-cliquez sur
`dirscope-ai.mcpb` (Claude pour ordinateur), ou copiez la configuration affichée (autres assistants).

* L'assistant voit les noms, tailles et dates, jamais le contenu, et seulement tant que le partage est actif.
* Il ne peut rien supprimer par DirScope.
* Ce qu'il lit est envoyé à son éditeur. Les noms de fichiers sensibles reconnus sont masqués avant le partage, mais ce tri
  n'est pas parfait et les noms de dossiers restent visibles.

## Suppression

Corbeille ou destruction définitive, toujours après confirmation. Détruire exige en plus une case à cocher. Un lien ou une
jonction est retiré sans toucher à sa cible. Les éléments protégés ci-dessous refusent les deux. La destruction libère
l'espace mais n'écrase pas les données : ce n'est pas un effacement sécurisé.

## Éléments inutilisés

L'onglet « Inutilisés » (ou `dirscope-cli --unused 365`) propose les éléments d'au moins 1 Mio sans activité depuis 6 mois
à 5 ans. DirScope ne supprime jamais rien de lui-même.

* **Dernière activité** : la plus récente des dates d'ouverture, de modification et de création. Un dossier est aussi
  récent que son fichier le plus récent. Date inconnue : l'élément est considéré comme récent.
* **Indice de 1 à 100** : 55 à un an, 78 à deux ans, 100 à cinq ans ; +20 pour un fichier temporaire, +10 pour un
  installateur, −10 pour un logiciel, une donnée d'application ou un projet, −15 pour un fichier personnel, −25 si sensible.
* **Protégés, ni proposés ni supprimables** : Windows, Program Files, ProgramData, fichiers « système », profils
  Windows, `AppData\*\Microsoft`, applications du Store, et les dossiers d'organisation comme Documents.
* **Pris en bloc** : un dossier contenant un logiciel ou un projet Git n'est jamais proposé par morceaux.
* **Sensible** : nom ou format évoquant identité, argent, mots de passe ou clés. La suppression exige une case à cocher.
  Le contenu n'est pas lu : un document sensible au nom banal n'est pas repéré.

Windows n'enregistre pas toujours l'ouverture des fichiers ; l'interface le signale quand c'est le cas.

## Compiler

```
cargo build --release      # target/release/dirscope et dirscope-cli
cargo test --release
```

## Organisation

| Dossier | Contenu |
|---|---|
| `crates/core` | Moteur : `ntfs` (MFT), `walk` (dossiers), `assemble` (arbre), `treemap`, `dupes` |
| `crates/gui` | Interface egui |
| `crates/cli` | Ligne de commande |
| `tools/compare-windows.ps1` | Contrôle croisé des moteurs et mesure face à WinDirStat |

## Mesures

Machine Windows Server de GitHub Actions, administrateur, `C:` avec 1,24 million de fichiers et 217 000 dossiers,
cache chaud, trois passages alternés par exécution. Tâche identique : analyser puis écrire un CSV complet.

| | DirScope | WinDirStat 2.9.3 |
|---|---|---|
| Durée, 1re exécution | 4,7 à 5,3 s | 9,3 à 10,1 s |
| Durée, 2e exécution | 5,0 à 5,7 s | 10,3 à 11,4 s |
| Espace occupé (Windows annonce 132,13 Go) | 132,11 Go | 140,04 Go dans le CSV |

L'écart de WinDirStat vient des liens physiques, comptés à chaque nom dans son export CSV.

Disque froid, le débit du disque domine : 9 à 13 s sur cette machine pour lire 1,3 Gio de MFT.

Sous Linux, 4 cœurs, image NTFS synthétique de 2 millions de fichiers en cache :

| Opération | Durée |
|---|---|
| Analyse, 1 thread | 0,61 s |
| Analyse, 4 threads | 0,25 à 0,31 s |
| Mise en page et rendu de la carte en 1920 × 1080 | 24 ms |
| Recherche d'un nom | 21 à 25 ms |

L'arbre occupe 72 octets par élément, noms compris (150 Mio pour 2,17 millions d'éléments).

Pour refaire la mesure : `tools/compare-windows.ps1 -Part windirstat` dans une console administrateur.

## Limites connues

* Un fichier à plusieurs noms (lien physique) n'est compté qu'une fois « sur disque ». Le nom qui porte la taille
  peut changer d'une analyse à l'autre, et supprimer un seul des noms ne libère pas l'espace.
* La taille logique compte chaque nom.
* Les fichiers de quelques centaines d'octets sont logés dans la MFT : ils comptent 0 sur disque en lecture directe.
* Le parcours des dossiers est moins exact que la MFT pour la taille occupée des fichiers système compactés à
  plusieurs noms : Windows ne met pas leur fiche de dossier à jour.
* Pas de surveillance en direct : utiliser « Actualiser » si le disque a changé.
* Corbeille Windows : chemins de moins de 260 caractères.

Analyse détaillée : [docs/ANALYSE-WINDIRSTAT.md](docs/ANALYSE-WINDIRSTAT.md). Licence : GPL v3 ou ultérieure.
