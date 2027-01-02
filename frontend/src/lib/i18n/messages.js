// Every interface text, as [Spanish, English]. Split by area; keys are unique across areas (checked by a test).
import common from './common.js';
import account from './account.js';
import settings from './settings.js';
import nav from './nav.js';
import home from './home.js';
import choices from './choices.js';
import search from './search.js';
import player from './player.js';
import imports from './imports.js';
import importReview from './importReview.js';
import playlists from './playlists.js';
import importAll from './importAll.js';
import tracks from './tracks.js';
import library from './library.js';
import device from './device.js';
import detail from './detail.js';
import stats from './stats.js';
import misc from './misc.js';
import recover from './recover.js';

export const areas = {common, account, settings, nav, home, choices, search, player, imports, importReview, playlists, importAll, tracks, library, device, detail, stats, misc, recover};
export default Object.assign({}, ...Object.values(areas));
