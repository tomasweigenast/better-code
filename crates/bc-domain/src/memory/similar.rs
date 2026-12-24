//! Which saved memories say something about the same as another one, so that
//! whoever saves it sees what it repeats or contradicts.

use std::collections::{BTreeSet, HashMap};

use bc_proto::{Memory, MemoryDraft};

use super::policy::{SIMILAR_MATCH, SIMILAR_MAX, SIMILAR_WORDS};
use super::text::{note_words, word_weight};

/// The words of the memories of a project, ready to be compared.
pub struct Similar<'a> {
    memories: &'a [Memory],
    /// The memories that have each form of a word, by their positions.
    having: HashMap<String, BTreeSet<usize>>,
    /// How much all the words of each memory weigh.
    weights: Vec<f64>,
}

impl<'a> Similar<'a> {
    pub fn new(memories: &'a [Memory]) -> Self {
        let words: Vec<_> = memories.iter().map(|memory| words(&memory.draft)).collect();
        let mut having: HashMap<String, BTreeSet<usize>> = HashMap::new();
        for (i, words) in words.iter().enumerate() {
            for form in words.iter().flatten() {
                having.entry(form.clone()).or_default().insert(i);
            }
        }
        let mut similar = Self { memories, having, weights: vec![] };
        let weigh = |words: &Vec<Vec<String>>| words.iter().map(|word| similar.weigh(word).0).sum();
        similar.weights = words.iter().map(weigh).collect();
        similar
    }

    /// How much a word weighs, and the memories that have it in any form.
    fn weigh(&self, forms: &[String]) -> (f64, BTreeSet<usize>) {
        let having: BTreeSet<usize> =
            forms.iter().filter_map(|form| self.having.get(form)).flatten().copied().collect();
        (word_weight(self.memories.len(), having.len()), having)
    }

    /// The ones that are about the same, the closest first. The one with the
    /// same topic is always there.
    pub fn to(&self, draft: &MemoryDraft) -> Vec<&'a Memory> {
        let mut all = 0.0;
        let mut common = vec![(0, 0.0); self.memories.len()];
        for word in words(draft) {
            let (weight, having) = self.weigh(&word);
            all += weight;
            for i in having {
                common[i].0 += 1;
                common[i].1 += weight;
            }
        }
        let mut found: Vec<(&Memory, f64)> = vec![];
        for ((memory, theirs), (count, weight)) in self.memories.iter().zip(&self.weights).zip(common) {
            let share = weight / (all * theirs).sqrt();
            if draft.topic.is_some() && draft.topic == memory.draft.topic {
                found.push((memory, f64::INFINITY));
            } else if count >= SIMILAR_WORDS && share >= SIMILAR_MATCH {
                found.push((memory, share));
            }
        }
        found.sort_by(|(_, a), (_, b)| b.total_cmp(a));
        found.into_iter().take(SIMILAR_MAX).map(|(memory, _)| memory).collect()
    }
}

/// Every word that says something, with its forms.
fn words(draft: &MemoryDraft) -> Vec<Vec<String>> {
    note_words(&format!("{} {} {}", draft.title, draft.content, draft.keywords))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(id: i64, title: &str, content: &str, topic: Option<&str>) -> Memory {
        Memory {
            id,
            project: 1,
            draft: draft(title, content, topic),
            pinned: false,
            by: Default::default(),
            created_at: 0,
            updated_at: 0,
            revision: 1,
            trust: Default::default(),
        }
    }

    fn draft(title: &str, content: &str, topic: Option<&str>) -> MemoryDraft {
        MemoryDraft {
            title: title.into(),
            content: content.into(),
            topic: topic.map(str::to_owned),
            ..Default::default()
        }
    }

    fn ids(memories: &[Memory], draft: &MemoryDraft) -> Vec<i64> {
        Similar::new(memories).to(draft).iter().map(|memory| memory.id).collect()
    }

    #[test]
    fn one_that_says_the_opposite_is_similar_and_the_others_are_not() {
        let memories = [
            memory(1, "Sesiones en Redis", "Las sesiones de usuario duran 24 horas.", None),
            memory(2, "Commits en inglés", "Con el alcance de la carpeta.", None),
            memory(3, "Rutas en plural", "Por ejemplo /orders.", None),
        ];
        let new = draft("La sesión dura 12 horas", "Las sesiones se acortaron por seguridad.", None);
        assert_eq!(ids(&memories, &new), [1]);
        assert_eq!(ids(&memories, &draft("Los íconos salen de Lucide", "No agregar otra.", None)), [0; 0]);
        assert_eq!(ids(&[], &new), [0; 0]);
    }

    #[test]
    fn the_one_with_its_topic_is_the_first_and_there_are_a_few_at_most() {
        let mut memories: Vec<_> =
            (1..=5).map(|id| memory(id, "Sesiones en Redis", "Duran 24 horas.", None)).collect();
        memories.push(memory(6, "Otra cosa", "Sin nada en común.", Some("auth/sessions")));
        let new = draft("Sesiones en Redis", "Duran 12 horas.", Some("auth/sessions"));
        let found = ids(&memories, &new);
        assert_eq!((found[0], found.len()), (6, SIMILAR_MAX));
    }
}
