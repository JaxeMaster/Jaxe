# Experimental texture record pool

For testing texture record exhaustion (#436), set `JAXE_TEXTURE_RECORDS=60000` before launch. This raises the minimum pool size to 60,000 on supported installations. It uses about 0.65 MB of additional heap space. Series S has limited headroom. Extended play and reuse of the additional records remain unverified. Unset the variable and restart to restore the original size. Other values leave the pool unchanged.
