//! Moteur d'analyse d'espace disque : balayage parallèle, arbre compact, treemap, doublons.
pub mod advice;
pub mod assemble;
pub mod dupes;
pub mod export;
pub mod lang;
pub mod names;
pub mod ntfs;
pub mod scan;
pub mod share;
pub mod sys;
pub mod treemap;
pub mod tree;
pub mod walk;

pub use scan::{scan, scan_many, Engine, Progress, ScanOptions, ScanReport, Stage};
pub use tree::{Node, Tree, NONE};
