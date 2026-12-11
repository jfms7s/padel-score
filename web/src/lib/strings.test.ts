import { describe, expect, it } from 'vitest';
import { strings as s } from './strings';

describe('strings', () => {
	it('plurals pick one or many', () => {
		const cases: [string, string][] = [
			[s.fence.lockedDropped(1), 'The coordinator entered the result. 1 queued tap dropped.'],
			[s.fence.lockedDropped(3), 'The coordinator entered the result. 3 queued taps dropped.'],
			[s.auth.ago(59), 'just now'],
			[s.auth.ago(60), '1 minute ago'],
			[s.auth.ago(150), '2 minutes ago'],
			[s.auth.errors.tooMany(1), 'Too many attempts. Try again in 1 minute.'],
			[s.auth.errors.tooMany(5), 'Too many attempts. Try again in 5 minutes.'],
			[s.linking.claimBadge(1), '1 claim'],
			[s.linking.claimBadge(2), '2 claims'],
			[s.events.unfinishedWarning(1), '1 match isn’t finished. Its court phone will stop working.'],
			[s.events.unfinishedWarning(2), '2 matches aren’t finished. Their court phones will stop working.'],
			[s.court.abandoned(1), "1 tap for the last match wasn't sent: the match left this court."],
			[s.court.abandoned(4), "4 taps for the last match weren't sent: the match left this court."],
			[s.tournament.teamsAndCourts(8, 1), '8 teams on 1 court'],
			[s.tournament.teamsAndCourts(8, 2), '8 teams on 2 courts'],
			[s.tournament.replayDiscards(['QF1']), 'Replay 1 match: QF1. Started matches lose their scores.'],
			[s.tournament.replayDiscards(['QF1', 'SF1']), 'Replay 2 matches: QF1, SF1. Started matches lose their scores.'],
			[s.calendar.boardGames(0), 'No games yet'],
			[s.calendar.boardGames(1), '1 game'],
			[s.calendar.boardGames(3), '3 games'],
			[s.calendar.placesOpen(1), '1 place open'],
			[s.calendar.placesOpen(2), '2 places open'],
			[s.home.older(1), '1 older unfinished match · tidy up'],
			[s.home.older(2), '2 older unfinished matches · tidy up'],
			[s.home.claims(1), '1 claim to approve'],
			[s.home.claims(3), '3 claims to approve'],
			[s.boards.members(1), '1 person'],
			[s.boards.members(5), '5 people'],
			[s.boards.line(0), 'Nobody in line'],
			[s.boards.line(2), '2 in line'],
			[s.boards.cellLabel('Mon 18:00', 0), 'Mon 18:00'],
			[s.boards.cellLabel('Mon 18:00', 1), 'Mon 18:00, 1 other free'],
			[s.boards.cellLabel('Mon 18:00', 3), 'Mon 18:00, 3 others free'],
			[s.signups.summary(3, null), '3 in the event'],
			[s.signups.summary(3, 8), '3 of 8 places'],
			[s.signups.handAdded(1), '1 team added by you'],
			[s.signups.handAdded(2), '2 teams added by you'],
			[s.scheduled.short(1), 'One player missing'],
			[s.scheduled.short(2), '2 players missing'],
			[s.desk.phones(1), '1 phone'],
			[s.desk.phones(2), '2 phones'],
			[s.organise.solo(1), '1 solo waiting to pair'],
			[s.organise.solo(2), '2 solo waiting to pair'],
			[s.organise.gamesFormed(1), '1 game formed'],
			[s.organise.gamesFormed(2), '2 games formed'],
			[s.organise.signupsText(1, 2, 0), '1 team · 2 solo · 0 in line'],
			[s.organise.signupsText(4, 0, 3), '4 teams · 0 solo · 3 in line'],
			[s.organise.boardStats(1, 1), '1 person · 1 game'],
			[s.organise.boardStats(6, 2), '6 people · 2 games']
		];
		for (const [got, want] of cases) expect(got).toBe(want);
	});

	it('the take report lists only what happened', () => {
		expect(s.signups.takeReport(1, 0, 0)).toBe('1 team taken.');
		expect(s.signups.takeReport(4, 1, 2)).toBe(
			'4 teams taken · 1 skipped: a player is already in a team · 2 still waiting.'
		);
		expect(s.signups.takeReport(4, 2, 0)).toBe('4 teams taken · 2 skipped: a player is already in a team.');
	});

	it('rounds, waves and places read in order', () => {
		expect(s.nonStop.roundWave(2, 5, 1, 1)).toBe('Round 2 of 5');
		expect(s.nonStop.roundWave(2, 5, 1, 2)).toBe('Round 2 of 5, wave 1 of 2');
		expect(s.nonStop.slotText(3, 2, 1)).toBe('round 3');
		expect(s.nonStop.slotText(3, 2, 2)).toBe('round 3, wave 2');
		expect(s.nonStop.roundOf(1, 7)).toBe('Round 1 of 7');
		expect(s.nonStop.waveOf(2, 3)).toBe('Wave 2 of 3');
		expect(s.nonStop.start('round 3')).toBe('Start round 3');
		expect(s.nonStop.endNowConfirm('round 3')).toBe('End round 3 now? Time is up for every match in it.');
		expect(s.nonStop.afterRound(4)).toBe('After round 4');
		expect(s.nonStop.roundHeading(4)).toBe('Round 4');
		expect(s.nonStop.courtName('Centre')).toBe('Court: Centre');
		expect(s.events.place(1, 1)).toBe('1st');
		expect(s.events.place(3, 4)).toBe('3rd–4th');
		expect(s.events.place(11, 12)).toBe('11th–12th');
		expect(s.events.place(21, 22)).toBe('21st–22nd');
		expect(s.history.placing(2, 2, 8, 'non_stop')).toBe('2nd of 8, non-stop');
		expect(s.tournament.fullPlacementState(true)).toBe('Losers keep playing: On');
		expect(s.tournament.fullPlacementState(false)).toBe('Losers keep playing: Off');
		expect(s.tournament.heldWarning('QF1', null)).toBe('QF1’s result changed after a later match started.');
		expect(s.tournament.heldWarning('QF1', 'SF1')).toBe('QF1’s result changed after SF1 started.');
	});

	it('names fill their templates', () => {
		const cases: [string, string][] = [
			[s.changeEnds.levelInSet(3, 3, 2), 'Change ends. 3–3 in set 2.'],
			[s.changeEnds.tieBreakLevel(3, 3), 'Change ends. 3–3 in the tie-break.'],
			[s.changeEnds.level(1, 1), 'Change ends. 1–1.'],
			[s.fence.pointShort('Ana'), 'Point Ana'],
			[s.fence.set(2), 'Set 2'],
			[s.fence.pointToServing('Ana / Marta', 'Ana'), 'Point to Ana / Marta, Ana serving'],
			[s.fence.failed('Offline.'), "Couldn't send that. Offline."],
			[s.queue.failed('Bad.'), "The server didn't take the taps made offline. Bad."],
			[s.auth.invite.invitedBy('Ana'), 'Ana invited you.'],
			[s.auth.invite.expires('1 May'), 'The invite is good until 1 May.'],
			[s.auth.accountPage.signedInAs('Ana', 'a@x.pt'), 'Signed in as Ana (a@x.pt).'],
			[s.auth.accountPage.usedBy('Rui'), 'Used by Rui'],
			[s.auth.accountPage.madeOn('1 May'), 'Made 1 May'],
			[s.auth.accountPage.revokeInvite('1 May'), 'Revoke the invite made 1 May'],
			[s.auth.accountPage.lastUsed('today'), 'Last used today'],
			[s.auth.accountPage.revokeDevice('Pixel'), 'Revoke Pixel'],
			[s.auth.adminPage.invitedBy('Ana'), 'Invited by Ana'],
			[s.auth.adminPage.disableUser('Rui'), 'Disable Rui'],
			[s.auth.adminPage.enableUser('Rui'), 'Enable Rui'],
			[s.auth.adminPage.resetLinkFor('Rui'), 'Create a reset link for Rui'],
			[s.auth.adminPage.resetTitle('Rui'), 'Reset link for Rui'],
			[s.auth.link.device('Pixel'), 'Pixel wants to sign in to your account.'],
			[s.auth.link.made('just now'), 'The code was made just now.'],
			[s.auth.share.timeLeft('9:41'), 'Good for 9:41'],
			[s.players.added('Bea'), 'Bea is on your list.'],
			[s.players.restored('Bea'), 'Bea is back on your list.'],
			[s.players.already('Bea'), 'Bea is already on your list.'],
			[s.players.openLabel('Bea'), 'Open Bea’s page'],
			[s.players.renameLabel('Bea'), 'Rename Bea'],
			[s.players.newName('Bea'), 'New name for Bea'],
			[s.players.archiveLabel('Bea'), 'Archive Bea'],
			[s.players.restoreLabel('Bea'), 'Restore Bea'],
			[s.players.suggestions('Player 1'), 'Players for Player 1'],
			[s.linking.linkCodeTitle('Rui'), 'Link code for Rui'],
			[s.linking.unlinkConfirm('Rui'), 'Unlink Rui? Their matches stay in your history.'],
			[s.linking.event(1), '1 event'],
			[s.linking.page.is('Rui', 'Ana'), 'Rui, in Ana’s players'],
			[s.linking.claimFor('Bea', 'b@x.pt'), 'Bea (b@x.pt)'],
			[s.linking.claimOn('Rui'), 'Says they are Rui'],
			[s.linking.approveLabel('Bea', 'Rui'), 'Approve Bea as Rui'],
			[s.linking.approved('Rui'), 'Rui is now linked.'],
			[s.linking.declineLabel('Bea', 'Rui'), 'Decline Bea as Rui'],
			[s.linking.declineConfirm('Bea', 'Rui'), 'Decline Bea as Rui?'],
			[s.linking.byCoordinator('Ana'), 'Coordinator: Ana'],
			[s.linking.thatsMeLabel('Rui'), 'That’s me: Rui'],
			[s.linking.sheet.is('Rui', 'Ana'), 'Rui, in Ana’s players'],
			[s.linking.sheet.needsApproval('Ana'), 'Ana has to approve before you are linked. You see no scores until then.'],
			[s.linking.sheet.sent('Ana'), 'Sent. Ana will see it next time they open their players.'],
			[s.linking.publicProfile.title('Rui'), 'Rui’s results'],
			[s.history.finalViewLabel('A', 'B'), 'Final view of A v B'],
			[s.history.eventMatch('Cup', 'Match 1'), 'Cup · Match 1'],
			[s.history.placingIn('Cup', '3rd of 8'), 'Cup: 3rd of 8'],
			[s.events.teamPlayer(2), 'Player 2'],
			[s.events.renameLabel('Smash'), 'Rename Smash'],
			[s.events.newTeamName('Smash'), 'New name for Smash'],
			[s.events.removeLabel('Smash'), 'Remove Smash'],
			[s.events.scoringQr('Court 1'), 'Scoring QR code for Court 1'],
			[s.events.viewingQr('Court 1'), 'Viewing QR code for Court 1'],
			[s.events.copyLabel('Court 1', 'Scoring'), 'Copy the scoring link for Court 1'],
			[s.events.moveLabel('A v B'), 'Court for A v B'],
			[s.events.viewLabel('A v B'), 'View A v B'],
			[s.events.moveUp('Smash'), 'Move Smash up'],
			[s.events.moveDown('Smash'), 'Move Smash down'],
			[s.events.tiedLabel('A', 'B'), 'A and B share a place'],
			[s.events.sheet.title('A v B'), 'Result of A v B'],
			[s.events.sheet.overtimeWon('Smash'), 'Smash won it'],
			[s.court.upNext('A v B'), 'Up next: A v B'],
			[s.court.next('A v B'), 'Next: A v B'],
			[s.court.nextMatch('A v B'), 'Next match: A v B'],
			[s.court.matchLabel('QF1', 'A v B'), 'QF1: A v B'],
			[s.court.watchLabel('Court 1'), 'Watch Court 1'],
			[s.calendar.partnerWaiting('Cup'), 'Waiting for your partner in Cup'],
			[s.calendar.partnerShareTitle('Cup'), 'Cup: join my team'],
			[s.calendar.weekOf('1 May', '7 May'), '1 May – 7 May'],
			[s.calendar.teamsOpen(3, 8), '3 of 8 teams'],
			[s.boards.removeGuestConfirm('Bea'), 'Remove Bea? Their times and places go.'],
			[s.boards.claimGuestConfirm('Bea'), "Move Bea's times and places to your account?"],
			[s.boards.wereYou('Bea'), 'Were you Bea on this board?'],
			[s.boards.weekHeader('1', '7', 'May'), '1 – 7 May'],
			[s.boards.shareTitle('Thursday'), 'Thursday: game board'],
			[s.boards.by('Ana'), 'Made by Ana'],
			[s.boards.freeAt('Mon 18:00'), 'Free at Mon 18:00'],
			[s.gameSheet.swapPlayer('Rui', 'Mon 18:00'), 'Rui, Mon 18:00'],
			[s.gameSheet.requestSwap('Rui'), 'Rui asks to swap'],
			[s.gameSheet.requestTime('Rui'), 'Rui proposes a new time'],
			[s.signups.timeZoneNote('Europe/Lisbon'), 'Times are in your time zone, Europe/Lisbon.'],
			[s.signups.shareTitle('Cup'), 'Cup: sign up'],
			[s.signups.removeLabel('A / B'), 'Remove A / B'],
			[s.signups.splitLabel('A / B'), 'Split A / B'],
			[s.signups.pickForPair('Bea'), 'Pick Bea to pair'],
			[s.signups.pairPicked(1), '1 of 2 picked'],
			[s.signups.sharePartnerTitle('Cup'), 'Cup: join my team'],
			[s.scheduled.youAreIn(2), 'You are in · place 2'],
			[s.scheduled.youAreOnLine(1), 'You are on the waiting list · 1'],
			[s.scheduled.removeLabel('Rui'), 'Remove Rui'],
			[s.scheduled.removeConfirm('Rui'), 'Remove Rui from the match?'],
			[s.desk.next('QF1'), 'Next: QF1'],
			[s.desk.serving('Ana'), 'Ana serving'],
			[s.desk.typeResult('QF1'), 'Result for QF1'],
			[s.desk.freeCourt('Court 1'), 'Court 1 is free'],
			[s.organise.segment('Running', 2), 'Running · 2']
		];
		for (const [got, want] of cases) expect(got).toBe(want);
	});
});
