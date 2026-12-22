package com.requiem.app.homelab
import org.junit.Assert.*
import org.junit.Test
class MusicTrackTest {
    @Test fun mixedContextKeepsExternalReference(){assertEquals("external|fixture",com.requiem.app.playback.realTrackId("track|mixed|playlist|external|fixture"))}
    @Test fun navidromeIdentifiersSurviveQueueConversion(){
        val id="11111111-1111-4111-8111-111111111111"
        val s=MusicTrack("navidrome","song","Song","Artist").toSong().copy(musicTrack=null,
            musicBrainzId=id,artists=listOf(com.requiem.app.data.api.SongArtistRef("Artist",id)))
        assertEquals(id,s.asMusicTrack().recordingMbid)
        assertEquals(listOf(id),s.asMusicTrack().artistMbids)
    }
    @Test fun referenceNeverContainsProviderUrl(){val t=MusicTrack("authorized_http","fixture","Song","Artist");assertEquals("external|fixture",t.toSong().id);assertEquals(t,t.toSong().asMusicTrack())}
}
