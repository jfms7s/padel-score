-- 0019_unlimited_counts_games.sql. An unlimited match is now decided on games, not sets. Drop the
-- results saved under the sets rule and mark those matches unchecked, so the startup backfill
-- works their results out again.
DELETE FROM match_results WHERE match_id IN (
  SELECT id FROM matches WHERE json_extract(format, '$.sets.sets') = 'unlimited'
);
UPDATE matches SET results_checked_revision = NULL
  WHERE json_extract(format, '$.sets.sets') = 'unlimited';
